//! Quantitative places: which declarations a net is built with, against a
//! plain reckoning, and that the level of each is one a designer can make by
//! hand, whose `available` and `room` are worked out where they are left out;
//! that any story of writes from outside is that of a plain reckoning; and
//! that an act on tokens at one is refused, whatever it is given, and
//! changes nothing.

use std::any::Any;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use petritype::{
    AnyAmount, Command, CommandError, Event, Level, LevelRefusal, Net, NetBuilder, NetError,
    PlaceId, QuantityRef, Query, TokenId,
};

use crate::common::seeded;

/// `level`, with each step of `figure` given its figure, where it has one.
macro_rules! steps {
    ($level:expr $(, $figure:ident: $value:expr)* $(,)?) => {{
        let mut level = $level;
        $(if let Some(figure) = $value {
            level = level.$figure(figure);
        })*
        level
    }};
}

/// The figures `level` has, made by hand but for the tolerances: with what is
/// available and the room left out, and with both stated.
macro_rules! by_hand {
    ($level:expr) => {{
        let level = $level;
        let left_out = steps!(
            Level::of(level.amount).out(level.out).coming(level.coming).minimum(level.minimum),
            capacity: level.capacity,
            reading: level.reading,
        );
        let stated = steps!(left_out.available(level.available), room: level.room);
        [left_out, stated]
    }};
}

/// `units` eighths, which an `f64` holds exactly.
fn eighths(units: i64) -> f64 {
    units as f64 / 8.0
}

/// Which limit a refused write passed.
fn limit(reason: &NetError) -> &'static str {
    match reason {
        NetError::AmountPastCapacity { .. } => "place_full",
        NetError::AmountBelowMinimum { .. } => "below_minimum",
        _ => "another",
    }
}

/// What the events of a whole and of a real place add up to, once `amount`
/// was added or, `sign` below 0, removed.
fn moved((whole, real): (i64, f64), amount: AnyAmount, sign: i8) -> (i64, f64) {
    match amount {
        AnyAmount::Whole(amount) => (whole + i64::from(sign) * amount, real),
        AnyAmount::Real(amount) => (whole, real + f64::from(sign) * amount),
    }
}

/// Whether a refusal is of what is available or of the room.
fn is_of_a_figure_left_out<Q: PartialEq>(refused: &LevelRefusal<Q>) -> bool {
    matches!(
        refused,
        LevelRefusal::AvailableDiffers { .. }
            | LevelRefusal::RoomDiffers { .. }
            | LevelRefusal::NotFinite {
                figure: "available" | "room",
                ..
            }
            | LevelRefusal::BelowZero {
                figure: "available" | "room",
                ..
            }
    )
}

fn whole() -> impl Strategy<Value = i64> {
    prop_oneof![3 => -9_i64..=9, 1 => any::<i64>(), 1 => Just(i64::MIN), 1 => Just(i64::MAX)]
}

fn real() -> impl Strategy<Value = f64> {
    prop_oneof![
        4 => (-30_i32..=30).prop_map(|tenths| f64::from(tenths) / 10.0),
        1 => proptest::num::f64::ANY,
        1 => Just(f64::MIN),
        1 => Just(f64::MAX),
    ]
}

/// A whole number that is mostly 0 or a little more, as what is out is.
fn a_few_whole() -> impl Strategy<Value = i64> {
    prop_oneof![6 => 0_i64..=9, 1 => Just(i64::MAX), 1 => whole()]
}

/// What is given for a relative tolerance: a share, or none.
fn share() -> impl Strategy<Value = f64> {
    prop_oneof![
        5 => prop::sample::select(vec![1e-9, 1e-6, 0.125, 0.5]),
        1 => prop::sample::select(vec![0.0, 1e-10, 1.0]),
        1 => real(),
    ]
}

/// The like of reals.
fn a_few_real() -> impl Strategy<Value = f64> {
    prop_oneof![
        6 => (0_i32..=30).prop_map(|tenths| f64::from(tenths) / 10.0),
        1 => real(),
    ]
}

/// The figures a level is made of by hand, `None` for one left out.
#[derive(Debug, Clone, Copy)]
struct Stated<Q> {
    amount: Q,
    out: Q,
    coming: Q,
    minimum: Q,
    capacity: Option<Q>,
    available: Option<Q>,
    room: Option<Q>,
    reading: Option<Q>,
    absolute: Option<Q>,
    relative: Option<Q>,
}

/// The arithmetic of one kind of number, written out plainly.
trait Plain: Copy + PartialOrd + Default {
    fn finite(self) -> bool;
    /// `top` less each of `gone` in turn, within the range, 0 where that is
    /// below 0.
    fn less(top: Self, gone: &[Self]) -> Self;
    /// Whether two add up to more than `most`, where sums are exact.
    fn add_up_past(first: Self, second: Self, most: Self) -> bool;
    /// Whether it is the end of the range, which stands for more.
    fn stands_for_more(self) -> bool;
    /// Whether it is a present amount that stands for less, a real at the
    /// lower end of the range.
    fn stands_for_less(self) -> bool;
    /// Why no place has it for a relative tolerance.
    fn no_relative_tolerance(self) -> Option<LevelRefusal<Self>>;
    /// Why no place of these limits has both, each of which one may have.
    fn no_tolerances(both: [Self; 2], low: Self, high: Self) -> Option<LevelRefusal<Self>>;
}

impl Plain for i64 {
    fn finite(self) -> bool {
        true
    }

    fn less(top: i64, gone: &[i64]) -> i64 {
        let left = i128::from(top) - gone.iter().copied().map(i128::from).sum::<i128>();
        left.clamp(0, i128::from(i64::MAX)) as i64
    }

    fn add_up_past(first: i64, second: i64, most: i64) -> bool {
        i128::from(first) + i128::from(second) > i128::from(most)
    }

    fn stands_for_more(self) -> bool {
        self == i64::MAX
    }

    fn stands_for_less(self) -> bool {
        false
    }

    fn no_relative_tolerance(self) -> Option<LevelRefusal<i64>> {
        unreachable!("no tolerance in whole numbers")
    }

    fn no_tolerances(_: [i64; 2], _: i64, _: i64) -> Option<LevelRefusal<i64>> {
        unreachable!("no tolerance in whole numbers")
    }
}

impl Plain for f64 {
    fn finite(self) -> bool {
        self.is_finite()
    }

    fn less(top: f64, gone: &[f64]) -> f64 {
        let left = gone.iter().fold(top, |left, gone| left - gone);
        if left.is_finite() {
            return left.max(0.0);
        }
        // On halves the first step stays within the range, and a later one that
        // passes it leaves less than nothing.
        let half = gone.iter().fold(top / 2.0, |left, gone| left - gone / 2.0);
        (half * 2.0).clamp(0.0, f64::MAX)
    }

    fn add_up_past(_: f64, _: f64, _: f64) -> bool {
        false
    }

    fn stands_for_more(self) -> bool {
        self == f64::MAX
    }

    fn stands_for_less(self) -> bool {
        self == f64::MIN
    }

    fn no_relative_tolerance(self) -> Option<LevelRefusal<f64>> {
        if self < 1e-9 {
            Some(LevelRefusal::RelativeToleranceTooSmall {
                relative_tolerance: self,
                least: 1e-9,
            })
        } else {
            (self >= 1.0).then_some(LevelRefusal::RelativeToleranceNoShare {
                relative_tolerance: self,
            })
        }
    }

    fn no_tolerances(
        [absolute, relative]: [f64; 2],
        low: f64,
        high: f64,
    ) -> Option<LevelRefusal<f64>> {
        let allowed = (absolute + relative * low.abs().max(high.abs())).min(f64::MAX);
        let fit = low == high || allowed + allowed < high - low;
        (!fit).then_some(LevelRefusal::TolerancesTooLarge {
            absolute_tolerance: absolute,
            relative_tolerance: relative,
            allowed,
            capacity: high,
            minimum: low,
        })
    }
}

/// Every reason to refuse a level of these figures: those of each alone, and
/// then each check with the figures it reads, none of which is refused.
fn reasons_of<Q: Plain>(stated: Stated<Q>) -> Vec<LevelRefusal<Q>> {
    let zero = Q::default();
    let Stated {
        amount,
        out,
        coming,
        minimum,
        capacity,
        available,
        room,
        reading,
        absolute,
        relative,
    } = stated;
    let alone = [
        ("amount", Some(amount), true),
        ("out", Some(out), false),
        ("coming", Some(coming), false),
        ("minimum", Some(minimum), true),
        ("capacity", capacity, true),
        ("available", available, false),
        ("room", room, false),
        ("reading", reading, false),
        ("absolute_tolerance", absolute, false),
        ("relative_tolerance", relative, false),
    ];
    let mut refused = Vec::new();
    let mut found = Vec::new();
    for (figure, value, below_0) in alone {
        let Some(value) = value else { continue };
        if !value.finite() {
            found.push(LevelRefusal::NotFinite { figure, value });
        } else if value < zero && !below_0 {
            found.push(LevelRefusal::BelowZero { figure, value });
        } else {
            continue;
        }
        refused.push(figure);
    }
    let crossed = capacity.is_some_and(|capacity| capacity < minimum);
    let over = capacity.is_some_and(|capacity| amount > capacity);
    let floor = reading.map_or(minimum, |read| if read > minimum { read } else { minimum });
    let leaves = Q::less(amount, &[floor]);
    let room_left = capacity.map(|capacity| Q::less(capacity, &[amount, out, coming]));
    let more = out.stands_for_more() || coming.stands_for_more();
    let less = amount.stands_for_less();
    let of_reals = absolute.zip(relative);
    let no_share = relative.filter(|_| !refused.contains(&"relative_tolerance"));
    let no_share = no_share.and_then(Q::no_relative_tolerance);
    let too_large = of_reals
        .zip(capacity)
        .filter(|_| !crossed && no_share.is_none() && !refused.contains(&"relative_tolerance"))
        .and_then(|((absolute, relative), capacity)| {
            Q::no_tolerances([absolute, relative], minimum, capacity)
        });
    let checks: [(&[&str], Option<LevelRefusal<Q>>); 9] = [
        (
            &["minimum", "capacity"],
            capacity
                .filter(|_| crossed)
                .map(|capacity| LevelRefusal::InvalidCapacity { capacity, minimum }),
        ),
        (
            &["amount", "capacity"],
            capacity
                .filter(|_| over)
                .map(|capacity| LevelRefusal::PresentOverCapacity { amount, capacity }),
        ),
        (
            &["amount", "out", "capacity"],
            capacity
                .filter(|&capacity| !over && Q::add_up_past(amount, out, capacity))
                .map(|capacity| LevelRefusal::OverCapacity {
                    amount,
                    out,
                    capacity,
                }),
        ),
        (
            &["coming", "capacity"],
            (capacity.is_none() && coming > zero)
                .then_some(LevelRefusal::ComingWithoutCapacity { coming }),
        ),
        (&["relative_tolerance"], no_share),
        (&["absolute_tolerance", "minimum", "capacity"], too_large),
        (
            &["available", "amount", "minimum", "reading"],
            available
                .filter(|&available| available != leaves)
                .map(|available| LevelRefusal::AvailableDiffers {
                    available,
                    amount,
                    minimum,
                    reading,
                    expected: leaves,
                }),
        ),
        (
            &["room", "capacity"],
            room.filter(|_| capacity.is_none())
                .map(|_| LevelRefusal::RoomDiffers {
                    room,
                    expected: None,
                }),
        ),
        (
            &["room", "amount", "out", "coming", "capacity"],
            room.zip(room_left)
                .filter(|&(room, left)| (room > left && !less) || (room < left && !more))
                .map(|_| LevelRefusal::RoomDiffers {
                    room,
                    expected: room_left,
                }),
        ),
    ];
    let told = checks
        .into_iter()
        .filter(|(reads, _)| !reads.iter().any(|figure| refused.contains(figure)))
        .filter_map(|(_, reason)| reason);
    found.extend(told);
    found
}

/// Each reason in words, in which one that is not a number is itself.
fn in_words<Q>(reasons: &[LevelRefusal<Q>]) -> Vec<String>
where
    LevelRefusal<Q>: std::fmt::Display,
{
    reasons.iter().map(ToString::to_string).collect()
}

/// A net with one place of these figures, or how many reasons refuse it.
fn declared<Q>(
    place: impl FnOnce(&mut NetBuilder) -> QuantityRef<Q>,
) -> Result<(Net, QuantityRef<Q>), usize> {
    let mut b = NetBuilder::new();
    let place = place(&mut b);
    match b.build() {
        Ok(net) => Ok((net, place)),
        Err(petritype::BuildError::QuantitativePlaceRefused { reasons, .. }) => Err(reasons.len()),
        Err(other) => panic!("another refusal: {other}"),
    }
}

/// How many reasons refuse the tolerances of a real place of these limits,
/// `None` where they do not agree with each other.
fn refuses_tolerances(absolute: f64, relative: f64, limits: Option<(f64, Option<f64>)>) -> usize {
    let alone = [
        absolute.is_finite() && absolute >= 0.0,
        relative.is_finite() && (1e-9..1.0).contains(&relative),
    ];
    let alone = alone.into_iter().filter(|fits| !fits).count();
    let limits = limits.and_then(|(minimum, capacity)| Some((minimum, capacity?)));
    let too_large = limits.is_some_and(|(minimum, capacity)| {
        alone == 0 && f64::no_tolerances([absolute, relative], minimum, capacity).is_some()
    });
    alone + usize::from(too_large)
}

/// How many reasons refuse a place of these figures, `finite` telling
/// whether each is.
fn reasons<Q: PartialOrd + Copy>(
    minimum: Q,
    capacity: Option<Q>,
    number: Q,
    finite: fn(Q) -> bool,
) -> usize {
    let held = capacity.filter(|&capacity| finite(capacity));
    let endless = [Some(minimum), capacity, Some(number)]
        .into_iter()
        .flatten()
        .filter(|&figure| !finite(figure))
        .count();
    let crossed = finite(minimum) && held.is_some_and(|capacity| minimum > capacity);
    let over = finite(number) && held.is_some_and(|capacity| number > capacity);
    endless + usize::from(crossed) + usize::from(over)
}

/// What an act on tokens is, by a call that names the place by its id.
#[derive(Debug, Clone, Copy)]
enum Act {
    Extend,
    Set,
    Remove,
    RemoveCommand,
    Replace,
    Query,
}

fn act() -> impl Strategy<Value = Act> {
    use Act::{Extend, Query, Remove, RemoveCommand, Replace, Set};
    prop::sample::select(vec![Extend, Set, Remove, RemoveCommand, Replace, Query])
}

/// Does `act` at `place` with `given` tokens, numbers or words.
fn call(net: &mut Net, act: Act, place: PlaceId, given: &[bool], token: u64) -> Option<NetError> {
    let tokens = || -> Vec<Box<dyn Any + Send + Sync>> {
        let one = |&number: &bool| -> Box<dyn Any + Send + Sync> {
            if number {
                Box::new(3_i64)
            } else {
                Box::new("ale".to_owned())
            }
        };
        given.iter().map(one).collect()
    };
    let (token, own) = (TokenId::new(token), None);
    let command = match act {
        Act::Remove => return net.remove(place, token).err(),
        Act::Query => return net.query(&Query::new().in_places([place])).err(),
        Act::Extend => Command::Extend {
            place,
            tokens: tokens(),
            net: own,
        },
        Act::Set => Command::SetTokens {
            place,
            tokens: tokens(),
            net: own,
        },
        Act::RemoveCommand => Command::Remove {
            place,
            token,
            net: own,
        },
        Act::Replace => Command::Replace {
            place,
            token,
            value: Box::new(3_i64),
            net: own,
        },
    };
    match net.apply(command) {
        Err(CommandError::Net(refused)) => Some(refused),
        _ => None,
    }
}

proptest! {
    #![proptest_config(seeded(256))]

    #[test]
    fn a_place_is_built_where_its_whole_numbers_agree(
        minimum in whole(), capacity in prop::option::of(whole()), number in whole(),
    ) {
        let built = declared(|b| {
            let place = b.quantitative_place("Stock");
            b.minimum(place, minimum);
            if let Some(capacity) = capacity {
                b.capacity(place, capacity);
            }
            b.seed_amount(place, number);
            place
        });
        let expected = reasons(minimum, capacity, number, |_| true);
        match built {
            Err(refused) => prop_assert_eq!(refused, expected),
            Ok((net, place)) => {
                prop_assert_eq!(expected, 0);
                let level = net.level(place);
                prop_assert_eq!((level.minimum, level.capacity, level.amount), (minimum, capacity, number));
                for made in by_hand!(level) {
                    prop_assert_eq!(made.build(), Ok(level));
                }
            }
        }
    }

    #[test]
    fn a_place_is_built_where_its_reals_agree(
        minimum in real(), capacity in prop::option::of(real()), number in real(),
        absolute in prop::option::of(real()), relative in prop::option::of(share()),
    ) {
        let built = declared(|b| {
            let place = b.quantitative_place("Water");
            b.minimum(place, minimum);
            if let Some(capacity) = capacity {
                b.capacity(place, capacity);
            }
            if let Some(tolerance) = absolute {
                b.absolute_tolerance(place, tolerance);
            }
            if let Some(tolerance) = relative {
                b.relative_tolerance(place, tolerance);
            }
            b.seed_amount(place, number);
            place
        });
        let agree = reasons(minimum, capacity, f64::MIN, f64::is_finite) == 0;
        let limits = agree.then_some((minimum, capacity));
        let refused = refuses_tolerances(absolute.unwrap_or(0.0), relative.unwrap_or(1e-9), limits);
        let expected = reasons(minimum, capacity, number, f64::is_finite) + refused;
        match built {
            Err(refused) => prop_assert_eq!(refused, expected),
            Ok((net, place)) => {
                prop_assert_eq!(expected, 0);
                let level = net.level(place);
                prop_assert_eq!((level.minimum, level.capacity, level.amount), (minimum, capacity, number));
                prop_assert_eq!(level.absolute_tolerance, absolute.or(Some(0.0)));
                prop_assert_eq!(level.relative_tolerance, relative.or(Some(1e-9)));
                for made in by_hand!(level) {
                    let made = steps!(made, absolute_tolerance: absolute, relative_tolerance: relative);
                    prop_assert_eq!(made.build(), Ok(level));
                }
            }
        }
    }

    /// Whatever figures are given, what is worked out from them is what the
    /// same level states, and is never what a level is refused for.
    #[test]
    fn a_level_of_whole_numbers_works_out_what_is_left_out(
        (amount, minimum) in (whole(), whole()),
        (out, coming) in (a_few_whole(), a_few_whole()),
        capacity in prop::option::of(prop_oneof![9_i64..=40, whole()]),
        reading in prop::option::of(a_few_whole()),
    ) {
        let made = steps!(
            Level::of(amount).out(out).coming(coming).minimum(minimum),
            capacity: capacity,
            reading: reading,
        );
        match made.build() {
            Err(refused) => {
                let blamed = refused.reasons.iter().any(is_of_a_figure_left_out);
                prop_assert!(!blamed, "{refused}");
            }
            Ok(level) => {
                let within = |figure: i128| figure.clamp(0, i128::from(i64::MAX)) as i64;
                let floor = reading.map_or(minimum, |reading| reading.max(minimum));
                prop_assert_eq!(level.available, within(i128::from(amount) - i128::from(floor)));
                let room = capacity.map(|capacity| {
                    let gone = [amount, out, coming].map(i128::from).iter().sum::<i128>();
                    within(i128::from(capacity) - gone)
                });
                prop_assert_eq!(level.room, room);
                prop_assert_eq!(steps!(made.available(level.available), room: room).build(), Ok(level));
            }
        }
    }

    #[test]
    fn a_level_of_reals_works_out_what_is_left_out(
        (amount, minimum) in (real(), real()),
        (out, coming) in (a_few_real(), a_few_real()),
        capacity in prop::option::of(prop_oneof![
            (30_i32..=120).prop_map(|tenths| f64::from(tenths) / 10.0),
            real(),
        ]),
        reading in prop::option::of(a_few_real()),
        absolute in prop::option::weighted(0.2, real()),
        relative in prop::option::weighted(0.2, share()),
    ) {
        let made = steps!(
            Level::of(amount).out(out).coming(coming).minimum(minimum),
            capacity: capacity,
            reading: reading,
            absolute_tolerance: absolute,
            relative_tolerance: relative,
        );
        match made.build() {
            Err(refused) => {
                let blamed = refused.reasons.iter().any(is_of_a_figure_left_out);
                prop_assert!(!blamed, "{refused}");
            }
            Ok(level) => {
                let within = |figure: f64| figure.clamp(f64::MIN, f64::MAX);
                let floor = reading.map_or(minimum, |reading| reading.max(minimum));
                prop_assert_eq!(level.available, within(amount - floor).max(0.0));
                let room = capacity
                    .map(|capacity| within(within(within(capacity - amount) - out) - coming).max(0.0));
                prop_assert_eq!(level.room, room);
                prop_assert_eq!(steps!(made.available(level.available), room: room).build(), Ok(level));
            }
        }
    }

    /// Every reason a level is refused for, in order, against a plain
    /// reckoning.
    #[test]
    fn every_contradiction_of_a_level_of_whole_numbers_is_told(
        (amount, minimum) in (whole(), whole()), (out, coming) in (a_few_whole(), a_few_whole()),
        capacity in prop::option::of(prop_oneof![0_i64..=12, whole()]),
        (available, room, reading) in (
            prop::option::of(a_few_whole()),
            prop::option::of(a_few_whole()),
            prop::option::of(a_few_whole()),
        ),
    ) {
        let (absolute, relative) = (None, None);
        let stated = Stated {
            amount, out, coming, minimum, capacity, available, room, reading, absolute, relative,
        };
        let made = steps!(
            Level::of(amount).out(out).coming(coming).minimum(minimum),
            capacity: capacity,
            available: available,
            room: room,
            reading: reading,
        );
        let told = made.build().map_or_else(|refused| refused.reasons, |_| Vec::new());
        prop_assert_eq!(in_words(&told), in_words(&reasons_of(stated)));
    }

    #[test]
    fn every_contradiction_of_a_level_of_reals_is_told(
        (amount, minimum) in (real(), real()), (out, coming) in (a_few_real(), a_few_real()),
        capacity in prop::option::of(real()),
        (available, room, reading, absolute, relative) in (
            prop::option::of(a_few_real()),
            prop::option::of(a_few_real()),
            prop::option::of(a_few_real()),
            prop::option::of(a_few_real()),
            prop::option::of(share()),
        ),
    ) {
        let stated = Stated {
            absolute: absolute.or(Some(0.0)),
            relative: relative.or(Some(1e-9)),
            amount, out, coming, minimum, capacity, available, room, reading,
        };
        let made = steps!(
            Level::of(amount).out(out).coming(coming).minimum(minimum),
            capacity: capacity,
            available: available,
            room: room,
            reading: reading,
            absolute_tolerance: absolute,
            relative_tolerance: relative,
        );
        let told = made.build().map_or_else(|refused| refused.reasons, |_| Vec::new());
        prop_assert_eq!(in_words(&told), in_words(&reasons_of(stated)));
    }

    /// Each write is done or refused as the limits say, by the one or the
    /// other reason, and the events add up to the number: at a place of whole
    /// numbers, and at one of as many eighths, of which every sum is exact.
    #[test]
    fn any_story_of_writes_is_that_of_a_plain_reckoning(
        (minimum, span, start) in (-20_i64..=20, prop::option::of(0_i64..=40), -30_i64..=40),
        writes in prop::collection::vec((0_usize..3, 1_i64..=80, any::<bool>()), 0..12),
    ) {
        let capacity = span.map(|span| minimum + span);
        let mut now = capacity.map_or(start, |capacity| start.min(capacity));
        let mut b = NetBuilder::new();
        let till = b.quantitative_place::<i64>("Till");
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(till, now);
        b.seed_amount(vat, eighths(now));
        b.minimum(till, minimum);
        b.minimum(vat, eighths(minimum));
        if let Some(capacity) = capacity {
            b.capacity(till, capacity);
            b.capacity(vat, eighths(capacity));
        }
        b.exposed();
        let mut net = b.build().expect("limits that agree");
        net.record_events(true);
        let mut told = (now, eighths(now));
        for (write, amount, below) in writes {
            let given = if write == 2 && below { -amount } else { amount };
            let after = match write {
                0 => now + given,
                1 => now - given,
                _ => given,
            };
            let mut reasons = Vec::new();
            if write != 1 && capacity.is_some_and(|capacity| after > capacity) {
                reasons.push("place_full");
            }
            if after < minimum && after < now {
                reasons.push("below_minimum");
            }
            let outcomes = [
                [Net::add_amount, Net::remove_amount, Net::set_amount][write](&mut net, till, given),
                [Net::add_amount, Net::remove_amount, Net::set_amount][write](
                    &mut net, vat, eighths(given),
                ),
            ];
            for outcome in outcomes {
                let refused = outcome.err();
                let met: Vec<_> = refused.iter().flat_map(NetError::reasons).map(limit).collect();
                prop_assert_eq!(&met, &reasons);
            }
            let events: Vec<Event> = net.drain_events().collect();
            prop_assert_eq!(events.is_empty(), !reasons.is_empty());
            if reasons.is_empty() {
                now = after;
            }
            for event in &events {
                let (place, level) = match *event {
                    Event::AmountAdded { place, amount, level } => {
                        told = moved(told, amount, 1);
                        (place, level)
                    }
                    Event::AmountRemoved { place, amount, level } => {
                        told = moved(told, amount, -1);
                        (place, level)
                    }
                    ref other => return Err(TestCaseError::fail(format!("{other:?}"))),
                };
                prop_assert_eq!(net.any_level(place), Some(level));
            }
            prop_assert_eq!((net.level(till).amount, net.level(vat).amount), (now, eighths(now)));
            prop_assert_eq!(told, (now, eighths(now)));
        }
        #[cfg(feature = "serde")]
        {
            use petritype::serde_json::{json, to_value};
            let marking = net.export_marking().expect("a marking");
            let numbers = json!({"Till": now, "Vat": eighths(now)});
            prop_assert_eq!(to_value(marking).expect("JSON"), numbers);
        }
    }

    #[test]
    fn a_refused_act_on_tokens_changes_nothing(
        (whole, real, exposed) in (whole(), -30_i32..=30, any::<bool>()),
        acts in prop::collection::vec(
            (act(), 0_usize..3, prop::collection::vec(any::<bool>(), 0..3), 0_u64..3),
            1..12,
        ),
    ) {
        let mut b = NetBuilder::new();
        let keg = b.quantitative_place("Keg");
        b.seed_amount(keg, f64::from(real) / 10.0);
        b.port(keg);
        let cellar = b.build().expect("a cellar");
        let mut b = NetBuilder::new();
        let till = b.quantitative_place("Till");
        b.seed_amount(till, whole);
        let shut = b.quantitative_place::<f64>("Shut");
        b.port(shut);
        if exposed {
            b.exposed();
        }
        let orders = b.place::<i64>("Orders");
        b.seed(orders, [1, 2]);
        let place = b.subnet_place("Cellar", cellar);
        let mut net = b.build().expect("a tavern");
        net.record_events(true);
        let keg = PlaceId::new(place.id().index() + 1);
        let places = [till.id(), shut.id(), keg];
        let levels = places.map(|place| net.any_level(place));
        prop_assert!(levels.iter().all(Option::is_some));
        let counter = net.state_counter();
        for (act, at, given, token) in acts {
            let refused = call(&mut net, act, places[at], &given, token);
            let refused = refused.ok_or_else(|| TestCaseError::fail("not refused"))?;
            prop_assert!(
                matches!(&refused, NetError::QuantitativePlace { place, .. } if *place == places[at]),
                "{:?}", refused
            );
            prop_assert_eq!(places.map(|place| net.any_level(place)), levels);
            prop_assert_eq!((net.count(orders.id()), net.state_counter()), (2, counter));
            prop_assert_eq!(net.drain_events().count(), 0);
        }
    }
}
