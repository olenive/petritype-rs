//! The writes of a quantitative place's number from outside a firing
//! (`rules/from-outside.md` 1, 2): an amount added, one removed, the number
//! set, by a call of the program's, an erased [`Command`](crate::Command) or
//! a control's.
//!
//! A write is checked in the steps of a write of tokens
//! ([`outside`](crate::outside)) before anything changes, and a refused one
//! tells every reason that holds: what is given is no number the place takes;
//! the net's definition does not let the write in; the place as it stands,
//! its capacity or its minimum; and what a firing holds, the subnet of a
//! port, then the amount it reads. An amount that is nothing at the place is
//! told in place of what the place's limits and reads would say, and what is
//! no such number is compared with nothing. The arithmetic
//! ([`quantity`](crate::quantity)) judges the amount.
//!
//! No transition function writes one: a net it is lent is a
//! [`CarriedNet`](crate::CarriedNet), which has none of these.

use crate::error::NetError;
use crate::event::Event;
use crate::ids::{PlaceId, QuantityRef};
use crate::net::Net;
use crate::quantity::{
    Quantity, QuantityLimits, QuantityRefusal, QuantityRefusalReason, QuantityStanding,
    end_of_the_range, nothing_words, settled_number, too_small_words, written_amount,
};
use crate::quantity_place::{AnyAmount, QuantityKind, quantity_in};

/// What a write of an amount does. Hidden: for the runner, which writes one as JSON
/// (`Net::write_amount_given`).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmountAct {
    /// Adds it to what is present.
    Add,
    /// Removes it from what is present.
    Remove,
    /// Makes what is present that number.
    Set,
}

impl AmountAct {
    /// The write, as [`NetError::EncapsulatedNet`] says it.
    pub(crate) fn act(self) -> &'static str {
        match self {
            AmountAct::Add => "add an amount to",
            AmountAct::Remove => "remove an amount from",
            AmountAct::Set => "set the amount of",
        }
    }

    /// The command that does it, as a refusal at a place that is no
    /// quantitative one begins: only a command names one.
    pub(crate) fn command_at(self) -> &'static str {
        match self {
            AmountAct::Add => "an AddAmount at",
            AmountAct::Remove => "a RemoveAmount at",
            AmountAct::Set => "a SetAmount at",
        }
    }
}

/// Why a write is refused whatever it gives.
struct Beside {
    /// What the net's definition does not let in.
    definition: Vec<NetError>,
    /// The firings that hold the subnet of a port.
    holders: Vec<NetError>,
}

impl Beside {
    fn is_empty(&self) -> bool {
        self.definition.is_empty() && self.holders.is_empty()
    }
}

/// What is given that is no number a place takes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Unfit {
    /// What was given, where it is a number at all.
    pub(crate) amount: Option<AnyAmount>,
    /// Why, in words.
    pub(crate) why: String,
}

impl Net {
    /// Adds `amount`, a number above 0, to a quantitative place of this net:
    /// the program's way to put one in. Emits
    /// [`AmountAdded`](Event::AmountAdded).
    ///
    /// It is done whole or refused whole. A sum that rounding alone would
    /// carry past the capacity ends at it, and at a place of `f64` one that
    /// ends the same amount as a limit is at that limit, where the amount is
    /// larger than the difference the place's
    /// [tolerances](crate::NetBuilder::absolute_tolerance) allow. A place in a net inside this one is written there, in
    /// [`subnet_scope`](Net::subnet_scope) or
    /// [`nested_scope`](Net::nested_scope), and an encapsulated net only at
    /// its ports.
    ///
    /// ```
    /// use petritype::{NetBuilder, NetError};
    ///
    /// let mut b = NetBuilder::new();
    /// let water = b.quantitative_place::<f64>("Water");
    /// b.capacity(water, 2.0);
    /// b.minimum(water, 0.5);
    /// b.seed_amount(water, 1.0);
    /// b.port(water);
    /// let mut net = b.build()?;
    ///
    /// net.add_amount(water, 0.75)?;
    /// net.remove_amount(water, 1.25)?;
    /// assert_eq!(net.level(water).amount, 0.5);
    /// net.set_amount(water, 1.5)?;
    /// let refused = net.add_amount(water, 1.0).unwrap_err();
    /// assert_eq!(
    ///     refused.message_naming(None, None),
    ///     "place \"Water\" has a capacity of 2.0 and holds 1.5, so it has room for 0.5 and not \
    ///      for 1.0"
    /// );
    /// assert_eq!(net.level(water).amount, 1.5);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if `place` belongs to another net, told
    /// alone. Otherwise every reason that holds, the first leading and the
    /// others its [`also`](NetError#the-reasons-of-a-refused-write):
    /// [`NetError::UnfitAmount`] for a number that is not finite or not
    /// above 0; [`NetError::WithinTolerance`] for one no more than the
    /// place's absolute tolerance, or too small to change its number, which is
    /// nothing there, in place of what the place's own limits and reads would
    /// say;
    /// [`NetError::EncapsulatedNet`] when the rule of
    /// [encapsulated nets](Net::is_encapsulated) refuses the write; and a
    /// refusal of more than the room, what firings took and the room they
    /// reserved counted. The net is unchanged.
    pub fn add_amount<Q: Quantity>(
        &mut self,
        place: QuantityRef<Q>,
        amount: Q,
    ) -> Result<(), NetError> {
        self.write_own_amount(place, AmountAct::Add, amount)
    }

    /// Removes `amount`, a number above 0, from a quantitative place of this
    /// net. Emits [`AmountRemoved`](Event::AmountRemoved).
    ///
    /// # Errors
    ///
    /// As [`add_amount`](Net::add_amount)'s, but for the room: refused where
    /// it would leave less than the place's
    /// [minimum](crate::NetBuilder::minimum), and with
    /// [`NetError::AmountBeingRead`] where it would leave less than a firing
    /// reads there.
    pub fn remove_amount<Q: Quantity>(
        &mut self,
        place: QuantityRef<Q>,
        amount: Q,
    ) -> Result<(), NetError> {
        self.write_own_amount(place, AmountAct::Remove, amount)
    }

    /// Makes what is present at a quantitative place of this net `amount`,
    /// any number of its type. Emits what was present as
    /// [`AmountRemoved`](Event::AmountRemoved) and the number as
    /// [`AmountAdded`](Event::AmountAdded), once both are done.
    ///
    /// What firings took stays out beside it, and comes back, added, should
    /// its firing fail.
    ///
    /// # Errors
    ///
    /// As [`add_amount`](Net::add_amount)'s: refused where the number, with
    /// what is out and coming, would pass the capacity, where it is less than
    /// is present and less than the minimum, and with
    /// [`NetError::AmountBeingRead`] while any firing reads the place. A
    /// number of 0 or below, and one that is the same amount as what is
    /// present, is set like any other.
    pub fn set_amount<Q: Quantity>(
        &mut self,
        place: QuantityRef<Q>,
        amount: Q,
    ) -> Result<(), NetError> {
        self.write_own_amount(place, AmountAct::Set, amount)
    }

    fn write_own_amount<Q: Quantity>(
        &mut self,
        place: QuantityRef<Q>,
        act: AmountAct,
        amount: Q,
    ) -> Result<(), NetError> {
        if !self.takes.has(place.net()) {
            return Err(NetError::NoSuchPlace { place: place.id() });
        }
        self.write_amount(place.id(), act, Ok(amount))
    }

    /// The write `act` at `place`, a place of this net or a port of one of
    /// its subnets, of an amount whose type is not known as the program is
    /// compiled.
    pub(crate) fn write_any_amount(
        &mut self,
        place: PlaceId,
        act: AmountAct,
        amount: AnyAmount,
    ) -> Result<(), NetError> {
        fn read<Q: Quantity>(amount: AnyAmount) -> Result<Q, Unfit> {
            Q::serve(amount.into(), "the amount").map_err(|why| Unfit {
                amount: Some(amount),
                why,
            })
        }
        match self.check_quantitative(place, act.command_at())? {
            QuantityKind::Whole => self.write_amount(place, act, read::<i64>(amount)),
            QuantityKind::Real => self.write_amount(place, act, read::<f64>(amount)),
        }
    }

    /// Carries out the write `act` at `place`, a quantitative place of `Q`,
    /// or refuses it with every reason.
    fn write_amount<Q: Quantity>(
        &mut self,
        place: PlaceId,
        act: AmountAct,
        amount: Result<Q, Unfit>,
    ) -> Result<(), NetError> {
        let (amount, number) = self.judge_amount(place, act, amount)?;
        let (holder, at) = self.holder_mut(place);
        let kept = quantity_in::<Q>(&mut holder.places[at.0 as usize]);
        let before = Q::within(kept.standing().amount);
        kept.keep(number, act == AmountAct::Set);
        let level = kept.level();
        self.touch(place);

        let added = |amount: Q| Event::AmountAdded {
            place,
            amount: amount.any(),
            level: Q::any_level(level),
        };
        let removed = |amount: Q| Event::AmountRemoved {
            place,
            amount: amount.any(),
            level: Q::any_level(level),
        };
        match act {
            AmountAct::Add => self.emit(|| added(amount)),
            AmountAct::Remove => self.emit(|| removed(amount)),
            // One change, told once it is whole, all of it whatever an
            // observer does.
            AmountAct::Set => {
                let ((), panicked) = self.keeping_panics(|net| {
                    net.one_change(|net| {
                        net.emit(|| removed(before));
                        net.emit(|| added(level.amount));
                    });
                });
                crate::observe::resume(panicked);
            }
        }
        Ok(())
    }

    /// The amount as the place keeps it and the number the place then keeps,
    /// or every reason the write is refused for, in order.
    fn judge_amount<Q: Quantity>(
        &self,
        place: PlaceId,
        act: AmountAct,
        amount: Result<Q, Unfit>,
    ) -> Result<(Q, Q), NetError> {
        let beside = self.reasons_beside(place, act, &|| self.shields_around());
        self.judge_beside(place, act, amount, beside)
            .map_err(|reasons| {
                NetError::first_of(reasons).expect_err("a refused write has a reason")
            })
    }

    /// [`judge_amount`](Net::judge_amount), `beside` what refuses the write whatever it
    /// gives.
    fn judge_beside<Q: Quantity>(
        &self,
        place: PlaceId,
        act: AmountAct,
        amount: Result<Q, Unfit>,
        beside: Beside,
    ) -> Result<(Q, Q), Vec<NetError>> {
        let amount = amount.and_then(|amount| {
            let settled = match act {
                AmountAct::Set => settled_number(amount, "the amount"),
                AmountAct::Add | AmountAct::Remove => written_amount(amount),
            };
            settled.map_err(|why| Unfit {
                amount: Some(amount.any()),
                why: why.to_string(),
            })
        });
        let amount = match amount {
            Ok(amount) => amount,
            Err(unfit) => return Err(self.unfit_beside(place, unfit, beside)),
        };
        let (holder, at) = self.holder_of(place);
        let kept = holder.places[at.0 as usize]
            .quantity
            .as_deref()
            .and_then(Q::of)
            .expect("a quantitative place of this type");
        let refused = match kept.after(act, amount) {
            Ok(number) if beside.is_empty() => return Ok((amount, number)),
            Ok(_) => Vec::new(),
            Err(refused) => refused,
        };

        let standing = kept.standing();
        let (mut nothing, mut limits, mut being_read) = (None, Vec::new(), None);
        for refusal in refused {
            let told = self.amount_refused(place, act, amount, &standing, refusal);
            match refusal.reason {
                QuantityRefusalReason::WithinTolerance => nothing = Some(told),
                QuantityRefusalReason::AmountBeingRead => being_read = Some(told),
                QuantityRefusalReason::PlaceFull | QuantityRefusalReason::BelowMinimum => {
                    limits.push(told);
                }
            }
        }
        let mut reasons: Vec<NetError> = nothing.into_iter().collect();
        reasons.extend(beside.definition);
        reasons.extend(limits);
        reasons.extend(beside.holders);
        reasons.extend(being_read);
        Err(reasons)
    }

    /// The write `act` at `place`, a place of this net or a port of one of its
    /// subnets, of what is `given` as JSON: a whole number serves for the real nearest
    /// to it, and what is no number the place takes is a reason beside the others.
    /// Hidden: for the runner crate.
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] and [`NetError::NotQuantitative`], told alone; or
    /// what [`add_amount`](Net::add_amount), [`remove_amount`](Net::remove_amount) or
    /// [`set_amount`](Net::set_amount) is refused for.
    #[cfg(feature = "serde")]
    #[doc(hidden)]
    pub fn write_amount_given(
        &mut self,
        place: PlaceId,
        act: AmountAct,
        given: &serde_json::Value,
    ) -> Result<(), NetError> {
        let kind = self.check_quantitative(place, act.command_at())?;
        match AnyAmount::of_kind(kind, given.into(), "the amount") {
            Ok(amount) => self.write_any_amount(place, act, amount),
            Err(why) => Err(self.refuse_unfit(place, act, Unfit { amount: None, why })),
        }
    }

    /// Every reason [`write_amount_given`](Net::write_amount_given) is refused for, in
    /// order, `around` the nets around this one, the outermost last; none for one that
    /// would be done. Nothing is changed. Hidden: for the runner crate, as
    /// [`reasons_against_extend`](Net::reasons_against_extend) is.
    #[cfg(feature = "serde")]
    #[doc(hidden)]
    pub fn reasons_against_amount(
        &self,
        place: PlaceId,
        act: AmountAct,
        given: &serde_json::Value,
        around: &[&Net],
    ) -> Vec<NetError> {
        let kind = match self.check_quantitative(place, act.command_at()) {
            Ok(kind) => kind,
            Err(refused) => return vec![refused],
        };
        let around = || crate::outside::encapsulated_names(around);
        let beside = self.reasons_beside(place, act, &around);
        let judged = match AnyAmount::of_kind(kind, given.into(), "the amount") {
            Ok(AnyAmount::Whole(amount)) => {
                self.judge_beside(place, act, Ok(amount), beside).map(drop)
            }
            Ok(AnyAmount::Real(amount)) => {
                self.judge_beside(place, act, Ok(amount), beside).map(drop)
            }
            Err(why) => Err(self.unfit_beside(place, Unfit { amount: None, why }, beside)),
        };
        judged.err().unwrap_or_default()
    }

    /// The refusal of `unfit`, given to `place`, alone.
    pub(crate) fn unfit_amount(&self, place: PlaceId, unfit: Unfit) -> NetError {
        NetError::UnfitAmount {
            place,
            name: self.place_name(place),
            amount: unfit.amount,
            why: unfit.why.into(),
            also: Box::default(),
        }
    }

    /// The refusal of `unfit`, given to `place`, which is compared with
    /// nothing there, with every other reason.
    #[cfg(feature = "serde")]
    pub(crate) fn refuse_unfit(&self, place: PlaceId, act: AmountAct, unfit: Unfit) -> NetError {
        let beside = self.reasons_beside(place, act, &|| self.shields_around());
        NetError::first_of(self.unfit_beside(place, unfit, beside))
            .expect_err("a refused write has a reason")
    }

    /// The reasons of a write of what is `unfit`, `beside` those of the write itself.
    fn unfit_beside(&self, place: PlaceId, unfit: Unfit, beside: Beside) -> Vec<NetError> {
        let mut reasons = vec![self.unfit_amount(place, unfit)];
        reasons.extend(beside.definition);
        reasons.extend(beside.holders);
        reasons
    }

    /// What refuses the write `act` at `place` whatever it gives, `around` the
    /// encapsulated nets around this one, by name.
    fn reasons_beside(
        &self,
        place: PlaceId,
        act: AmountAct,
        around: &dyn Fn() -> Vec<String>,
    ) -> Beside {
        let meta = &self.places[place.0 as usize].meta;
        let mut definition = Vec::new();
        definition.extend(self.not_a_port(meta, act.act()));
        definition.extend(self.shut_around(meta, act.act(), around));
        let holders = meta
            .window
            .map(|window| self.holding_subnet(window.subnet))
            .into_iter()
            .flatten()
            .collect();
        Beside {
            definition,
            holders,
        }
    }

    /// The error of one `refusal` of the write `act` of `amount` at `place`,
    /// where `standing` stands.
    fn amount_refused<Q: Quantity>(
        &self,
        place: PlaceId,
        act: AmountAct,
        amount: Q,
        standing: &QuantityStanding<Q>,
        refusal: QuantityRefusal<Q>,
    ) -> NetError {
        let name = self.place_name(place);
        let QuantityRefusal { reason, asked, had } = refusal;
        let sets = act == AmountAct::Set;
        let present = Q::within(standing.amount);
        let (asked, had_words) = (asked.text(), had.text());
        let may_be_removed = format!(", so {had_words} may be removed and not {asked}");
        match reason {
            QuantityRefusalReason::WithinTolerance => {
                let tolerance = standing.limits.absolute_tolerance().unwrap_or(Q::ZERO);
                let why = if amount <= tolerance {
                    nothing_words(&name, amount.any(), tolerance.any(), "the amount")
                } else {
                    let (amount, place) = (
                        format!("the amount {asked}"),
                        format!("quantitative place {name:?}"),
                    );
                    too_small_words(&amount, had, &place)
                };
                NetError::WithinTolerance {
                    place,
                    name,
                    amount: amount.any(),
                    absolute_tolerance: tolerance.any(),
                    why: why.into(),
                    also: Box::default(),
                }
            }
            QuantityRefusalReason::PlaceFull => {
                let under_way = under_way_words(standing);
                let (most, ends) = most_words(standing.limits);
                let there = if sets { Q::ZERO } else { present };
                let words = if !sets {
                    format!(
                        "{most}{ends} and holds {}{under_way}, so it has room for {had_words} and \
                         not for {asked}",
                        present.text()
                    )
                } else if under_way.is_empty() {
                    format!("{most}, and {} is above it", amount.text())
                } else {
                    let sum = format!("{}{under_way}, comes to {asked}", amount.text());
                    format!("{most}, and {sum}")
                };
                NetError::AmountPastCapacity {
                    place,
                    name: name.into(),
                    capacity: standing.limits.top().any(),
                    held: Q::within(standing.comes_to(there.reckoned())).any(),
                    present: present.any(),
                    adding: amount.any(),
                    why: words.into(),
                    also: Box::default(),
                }
            }
            QuantityRefusalReason::BelowMinimum => {
                let minimum = standing.limits.minimum;
                let rest = if sets {
                    format!(", and {asked} is less than both")
                } else {
                    may_be_removed
                };
                let left = if sets {
                    amount
                } else {
                    Q::within(present.reckoned() - amount.reckoned())
                };
                NetError::AmountBelowMinimum {
                    place,
                    name: name.into(),
                    minimum: minimum.any(),
                    present: present.any(),
                    left: left.any(),
                    why: format!(
                        "keeps {} and holds {}{rest}",
                        minimum.text(),
                        present.text()
                    )
                    .into(),
                    also: Box::default(),
                }
            }
            QuantityRefusalReason::AmountBeingRead => {
                let rest = if sets {
                    ", and the amount is set only while none reads it".to_owned()
                } else {
                    may_be_removed
                };
                let reading = standing.reading.expect("a refusal of what is read");
                let read_by = self.reads_most(place);
                let between_tries = read_by.as_ref().is_some_and(|reads| reads.between_tries);
                let read_by = read_by.map(|reads| reads.for_a_refusal(None));
                NetError::AmountBeingRead {
                    place,
                    name,
                    amount: amount.any(),
                    present: present.any(),
                    reading: reading.any(),
                    read_by: Box::new(read_by.unwrap_or_default()),
                    between_tries,
                    why: rest.into(),
                    also: Box::default(),
                }
            }
        }
    }
}

/// What firings hold at a place, in words that follow what it holds, a figure
/// past the range as its end; empty for nothing.
pub(crate) fn under_way_words<Q: Quantity>(standing: &QuantityStanding<Q>) -> String {
    if standing.out + standing.coming == Q::ZERO.reckoned() {
        return String::new();
    }
    format!(
        ", with {} out and {} coming by firings reserved, in flight or between tries",
        Q::within(standing.out).text(),
        Q::within(standing.coming).text()
    )
}

/// What bounds a place of `limits` from above, in words that follow its name,
/// and the comma that ends them where another clause follows with "and".
pub(crate) fn most_words<Q: Quantity>(limits: QuantityLimits<Q>) -> (String, &'static str) {
    match limits.capacity {
        Some(capacity) => (format!("has a capacity of {}", capacity.text()), ""),
        None => (format!("may hold at most {}", end_of_the_range::<Q>()), ","),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quantity::{QuantityHold, QuantitySealed};
    use crate::quantity_place::HeldFrom;
    use crate::{Lent, NetBuilder, TakeArc};

    /// Has firings of the net itself hold `holds` at `place`.
    fn hold<Q: Quantity>(
        net: &mut Net,
        place: QuantityRef<Q>,
        holds: impl IntoIterator<Item = QuantityHold<Q>>,
    ) {
        let kept = quantity_in::<Q>(&mut net.places[place.id().0 as usize]);
        for (firing, hold) in (1..).zip(holds) {
            kept.hold((HeldFrom::ItsNet, firing), hold);
        }
    }

    fn take<Q: Quantity>(amount: Q) -> QuantityHold<Q> {
        QuantityHold::of_firing(Some(amount), None, None)
    }

    fn put<Q: Quantity>(amount: Q) -> QuantityHold<Q> {
        QuantityHold::of_firing(None, Some(amount), None)
    }

    fn read<Q: Quantity>(amount: Q) -> QuantityHold<Q> {
        QuantityHold::of_firing(None, None, Some(amount))
    }

    /// `Tank` as a drain of 2.5 and a fill of 3.0 under way leave it.
    fn tank() -> (Net, QuantityRef<f64>) {
        let mut b = NetBuilder::new();
        let tank = b.quantitative_place("Tank");
        b.seed_amount(tank, 6.0);
        b.minimum(tank, 1.0);
        b.capacity(tank, 10.0);
        b.port(tank);
        let mut net = b.build().expect("a tank");
        hold(&mut net, tank, [take(2.5), put(3.0)]);
        (net, tank)
    }

    fn till(amount: i64, minimum: i64, capacity: Option<i64>) -> (Net, QuantityRef<i64>) {
        let mut b = NetBuilder::new();
        let till = b.quantitative_place("Till");
        b.seed_amount(till, amount);
        b.minimum(till, minimum);
        if let Some(capacity) = capacity {
            b.capacity(till, capacity);
        }
        b.port(till);
        (b.build().expect("a till"), till)
    }

    /// Each reason of a refusal, in words.
    #[track_caller]
    fn told(refused: Result<(), NetError>) -> Vec<String> {
        let refused = refused.expect_err("refused");
        refused
            .reasons()
            .map(|reason| {
                let words = reason.message_naming(None, None);
                words.split("; also, ").next().expect("words").to_owned()
            })
            .collect()
    }

    #[test]
    fn a_write_counts_what_firings_took_and_the_room_they_reserved() {
        let (mut net, tank) = tank();
        let under_way =
            "with 2.5 out and 3.0 coming by firings reserved, in flight or between tries";
        assert_eq!(
            told(net.add_amount(tank, 1.5)),
            [format!(
                "place \"Tank\" has a capacity of 10.0 and holds 3.5, {under_way}, so it has \
                 room for 1.0 and not for 1.5"
            )]
        );
        let refused = net.add_amount(tank, 1.5).expect_err("refused");
        assert!(matches!(
            refused,
            NetError::AmountPastCapacity { held: AnyAmount::Real(held), .. } if held == 9.0
        ));
        assert_eq!(
            told(net.set_amount(tank, 5.0)),
            [format!(
                "place \"Tank\" has a capacity of 10.0, and 5.0, {under_way}, comes to 10.5"
            )]
        );
        let refused = net.set_amount(tank, 5.0).expect_err("refused");
        assert!(matches!(
            refused,
            NetError::AmountPastCapacity { held: AnyAmount::Real(held), .. } if held == 5.5
        ));
        assert_eq!(
            told(net.set_amount(tank, 0.5)),
            ["place \"Tank\" keeps 1.0 and holds 3.5, and 0.5 is less than both"]
        );
        net.add_amount(tank, 1.0).expect("room for 1.0");
        let level = net.level(tank);
        assert_eq!(
            (level.amount, level.out, level.coming, level.room),
            (4.5, 2.5, 3.0, Some(0.0))
        );
    }

    #[test]
    fn a_set_past_the_range_while_firings_hold_an_amount_is_told_in_one_sentence() {
        let (mut net, till) = till(7, 0, None);
        hold(&mut net, till, [take(5)]);
        assert_eq!(
            told(net.set_amount(till, i64::MAX)),
            [
                "place \"Till\" may hold at most 9223372036854775807, the end of the range of a \
                 whole number, and 9223372036854775807, with 5 out and 0 coming by firings \
                 reserved, in flight or between tries, comes to 9223372036854775807"
            ]
        );
    }

    #[test]
    fn a_set_leaves_what_firings_took_out_beside_it() {
        let (mut net, tank) = tank();
        net.record_events(true);
        net.set_amount(tank, 4.0).expect("9.5 in all");
        let level = net.level(tank);
        assert_eq!(
            (level.amount, level.out, level.coming, level.room),
            (4.0, 2.5, 3.0, Some(0.5))
        );
        let kept = quantity_in::<f64>(&mut net.places[0]);
        assert!(kept.holds().iter().all(|hold| hold.before_set));
        // What was present leaves out what firings took.
        let events: Vec<Event> = net.drain_events().collect();
        let level = f64::any_level(level);
        let place = tank.id();
        assert_eq!(
            events,
            [
                Event::AmountRemoved {
                    place,
                    amount: AnyAmount::Real(3.5),
                    level
                },
                Event::AmountAdded {
                    place,
                    amount: AnyAmount::Real(4.0),
                    level
                },
            ]
        );
        net.remove_amount(tank, 3.0).expect("down to the minimum");
        assert_eq!(net.level(tank).amount, 1.0);
        let kept = quantity_in::<f64>(&mut net.places[0]);
        assert!(kept.holds().iter().all(|hold| hold.before_set));
    }

    /// As if none of the firings had been made; what was taken before a set
    /// is out beside the number. The net itself is as it was, and a snapshot
    /// reads it so.
    #[cfg(feature = "serde")]
    #[test]
    fn a_save_gives_back_what_firings_took() {
        let saved = |net: &Net| -> Option<f64> {
            let marking = net.export_marking().expect("a marking");
            serde_json::to_value(marking).expect("JSON")["Tank"].as_f64()
        };
        let (mut net, tank) = tank();
        assert_eq!(saved(&net), Some(6.0));
        net.set_amount(tank, 4.0).expect("9.5 in all");
        assert_eq!(saved(&net), Some(6.5));
        assert_eq!(net.level(tank).amount, 4.0);
        let taken = net.snapshot().expect("a snapshot");
        assert_eq!(taken.level(tank), net.level(tank));
        assert_eq!(taken.level(tank).out, 2.5);
    }

    #[test]
    fn an_amount_added_or_removed_is_no_set() {
        let (mut net, tank) = tank();
        net.add_amount(tank, 0.5).expect("room");
        net.remove_amount(tank, 0.5).expect("there");
        let kept = quantity_in::<f64>(&mut net.places[0]);
        assert!(kept.holds().iter().all(|hold| !hold.before_set));
    }

    #[test]
    fn a_write_that_would_leave_less_than_a_firing_reads_is_refused() {
        let (mut net, till) = till(8, 1, None);
        hold(&mut net, till, [read(5), read(2)]);
        net.remove_amount(till, 1).expect("7 left, 5 read");
        let refused = net.remove_amount(till, 4).expect_err("3 left");
        let whole = AnyAmount::Whole;
        let NetError::AmountBeingRead {
            amount,
            present,
            reading,
            ref also,
            ..
        } = refused
        else {
            panic!("{refused}");
        };
        assert_eq!([amount, present, reading], [4, 7, 5].map(whole));
        assert!(also.is_empty());
        assert_eq!(
            refused.to_string(),
            format!(
                "firings read 5 of the 7 that place \"Till\" ({:?}) holds, so 2 may be removed \
                 and not 4",
                till.id()
            )
        );
        assert_eq!(
            told(net.set_amount(till, 7)),
            [
                "firings read 5 of the 7 that place \"Till\" holds, and the amount is set only \
                 while none reads it"
            ]
        );
        net.add_amount(till, 4).expect("a read refuses no more");
        assert_eq!(net.level(till).amount, 11);
    }

    #[test]
    fn a_set_past_a_limit_of_a_place_being_read_tells_both() {
        for (number, limit) in [
            (6, "place \"Till\" has a capacity of 5, and 6 is above it"),
            (
                0,
                "place \"Till\" keeps 1 and holds 3, and 0 is less than both",
            ),
        ] {
            let (mut net, till) = till(3, 1, Some(5));
            hold(&mut net, till, [read(2)]);
            let read = "firings read 2 of the 3 that place \"Till\" holds, and the amount is set \
                        only while none reads it";
            assert_eq!(told(net.set_amount(till, number)), [limit, read]);
        }
    }

    #[test]
    fn past_the_range_what_firings_hold_is_told_after_one_comma() {
        let (mut net, till) = till(9, 0, None);
        hold(&mut net, till, [take(5)]);
        assert_eq!(
            told(net.set_amount(till, i64::MAX)),
            [
                "place \"Till\" may hold at most 9223372036854775807, the end of the range of a \
                 whole number, and 9223372036854775807, with 5 out and 0 coming by firings \
                 reserved, in flight or between tries, comes to 9223372036854775807"
            ]
        );
    }

    /// What the refusal of a put, of an amount added and of a number set say that
    /// firings hold at `Vat`, and the `held` of the two writes, as text.
    fn told_of_what_firings_hold<Q: Quantity>(
        [amount, minimum]: [Q; 2],
        holds: [QuantityHold<Q>; 3],
        [put, set]: [Q; 2],
    ) -> ([String; 3], [String; 2]) {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<Q>("Vat");
        b.seed_amount(vat, amount);
        b.minimum(vat, minimum);
        b.port(vat);
        let mut fill = b.transition("Fill", (), (), || ());
        let fill = fill.amount_arc(vat.put(put).named("mix")).id();
        let mut net = b.build().expect("a vat");
        hold(&mut net, vat, holds);
        let status = net.transition_status(fill).expect("its status");
        let status = status.held_back.expect("no room").to_string();
        let fired = net.fire(fill).expect_err("no room").to_string();
        assert!(fired.contains(&status), "{fired}");
        let mut held = Vec::new();
        let [added, set] = [net.add_amount(vat, put), net.set_amount(vat, set)].map(|refused| {
            let refused = refused.expect_err("refused");
            let NetError::AmountPastCapacity { held: figure, .. } = &refused else {
                panic!("{refused}")
            };
            held.push(figure.to_string());
            refused.to_string()
        });
        let told = [status, added, set].map(|words| {
            for no_number in ["inf", "nan", "NaN"] {
                let mut words = words.split(|c: char| !c.is_alphanumeric());
                assert!(!words.any(|word| word == no_number));
            }
            let (_, from) = words.split_once(", with ").expect("what they hold");
            let (told, _) = from.split_once(" by firings reserved").expect("by whom");
            told.to_owned()
        });
        (told, held.try_into().expect("two writes"))
    }

    /// `held` is what is present, out and coming, right where what is out has
    /// passed the range.
    #[test]
    fn a_refusal_is_told_what_a_place_holds_past_a_step_that_passes_the_range() {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place("Vat");
        b.minimum(vat, -f64::MAX);
        b.port(vat);
        let mut net = b.build().expect("a vat");
        hold(&mut net, vat, [take(1e308).as_a_set_leaves(), take(1e308)]);
        net.add_amount(vat, 5e307).expect("room for it");
        assert_eq!(net.level(vat).amount, -5e307);
        let mut held = |write: fn(&mut Net, QuantityRef<f64>, f64) -> _, amount| {
            let refused: Result<(), NetError> = write(&mut net, vat, amount);
            let refused = refused.expect_err("no room");
            let words = refused.to_string();
            let NetError::AmountPastCapacity {
                held: AnyAmount::Real(held),
                ..
            } = refused
            else {
                panic!("{refused}")
            };
            (held, words)
        };
        let (added, words) = held(Net::add_amount, 5e307);
        assert!((added - 1.5e308).abs() < 1e294, "{added}");
        assert!(
            words.contains("so it has room for 2.976931348623"),
            "{words}"
        );
        assert!(words.ends_with("e+307 and not for 5e+307"), "{words}");
        let (set, words) = held(Net::set_amount, 0.0);
        assert_eq!(set, f64::MAX);
        assert!(
            words.ends_with("comes to 1.7976931348623157e+308"),
            "{words}"
        );
    }

    /// What it adds up to is no number of the place's kind.
    #[test]
    fn what_firings_hold_past_the_range_is_told_as_its_end() {
        const TOP: i64 = i64::MAX;
        const END: f64 = f64::MAX;
        const MUCH: i64 = 5_000_000_000_000_000_000;
        let (top, end) = ("9223372036854775807", "1.7976931348623157e+308");
        let told = |held: String, figures: [&str; 2]| {
            ([(); 3].map(|()| held.clone()), figures.map(str::to_owned))
        };
        let out = told_of_what_firings_hold([TOP, i64::MIN], [take(MUCH); 3], [TOP, TOP]);
        // 9223372036854775807 less 15000000000000000000 is present.
        assert_eq!(out, told(format!("{top} out and 0 coming"), [top, top]));
        let coming = told_of_what_firings_hold([i64::MIN; 2], [put(MUCH); 3], [MUCH, 0]);
        let held = ["5776627963145224192", top];
        assert_eq!(coming, told(format!("0 out and {top} coming"), held));
        let out = told_of_what_firings_hold([END, -END], [take(1e308); 3], [1e308, 1.0]);
        assert_eq!(out, told(format!("{end} out and 0.0 coming"), [end; 2]));
        let coming = told_of_what_firings_hold([-END; 2], [put(1e308); 3], [1e308, 1.0]);
        // -1.7976931348623157e+308 and 3e+308.
        let held = ["1.2023068651376843e+308", end];
        assert_eq!(coming, told(format!("0.0 out and {end} coming"), held));
    }

    #[test]
    fn an_amount_within_the_tolerance_is_told_without_the_read() {
        let mut b = NetBuilder::new();
        let syrup = b.quantitative_place("Syrup");
        b.seed_amount(syrup, 2.0);
        b.absolute_tolerance(syrup, 0.1);
        b.port(syrup);
        let mut net = b.build().expect("a jar");
        hold(&mut net, syrup, [read(2.0)]);
        for refused in [net.add_amount(syrup, 0.1), net.remove_amount(syrup, 0.1)] {
            let [only] = &told(refused)[..] else {
                panic!("one reason")
            };
            assert!(only.contains("is nothing there"), "{only}");
        }
    }

    /// A net, the encapsulated one around it and the firing that holds the
    /// subnet, each between the place's limits and what is read there.
    #[test]
    fn every_reason_is_told_in_the_order_of_a_write_of_tokens() {
        let mut b = NetBuilder::new();
        let keg = b.quantitative_place("Keg");
        b.seed_amount(keg, 1.5);
        b.minimum(keg, 0.5);
        b.absolute_tolerance(keg, 0.01);
        b.port(keg);
        let taps = b.place::<u32>("Taps");
        b.seed(taps, [1]);
        b.port(taps);
        let inner = b.build().expect("a cellar");
        let mut b = NetBuilder::new();
        let place = b.subnet_place("Cellar", inner);
        let open = b.place::<u32>("Open");
        let tap = b.port_of::<u32>(place, "Taps");
        let turn = b
            .transition(
                "Open tap",
                (TakeArc::new(tap).named("tap"),),
                (open.named("open"),),
                |tap: Lent<u32>| (*tap,),
            )
            .waits_for_launch()
            .id();
        let mut net = b.build().expect("a tavern");
        net.fire(turn).expect("enabled").expect("reserved");
        let subnet = net.places[place.id().0 as usize].subnet_net_mut();
        hold(subnet.expect("the cellar"), keg, [read(1.25)]);

        // The place this net has for the port, as a command names it.
        let port = net.place_named("Cellar").expect("the subnet place");
        let port = PlaceId(port.0 + 1);
        let kinds = |refused: Result<(), NetError>| -> Vec<&'static str> {
            let refused = refused.expect_err("refused");
            let kind = |reason: &NetError| match reason {
                NetError::UnfitAmount { .. } => "unfit",
                NetError::WithinTolerance { .. } => "within_tolerance",
                NetError::EncapsulatedNet { .. } => "encapsulated_net",
                NetError::AmountBelowMinimum { .. } => "below_minimum",
                NetError::SubnetHeld { .. } => "subnet_held",
                NetError::AmountBeingRead { .. } => "amount_being_read",
                other => panic!("another reason: {other}"),
            };
            refused.reasons().map(kind).collect()
        };
        let mut remove = |amount: f64| net.write_amount(port, AmountAct::Remove, Ok(amount));
        assert_eq!(
            kinds(remove(1.25)),
            [
                "encapsulated_net",
                "below_minimum",
                "subnet_held",
                "amount_being_read"
            ]
        );
        assert_eq!(
            kinds(remove(0.005)),
            ["within_tolerance", "encapsulated_net", "subnet_held"]
        );
        assert_eq!(
            kinds(remove(-1.0)),
            ["unfit", "encapsulated_net", "subnet_held"]
        );
        net.exposed = true;
        let fits = net.write_amount(port, AmountAct::Add, Ok(0.25));
        assert_eq!(kinds(fits), ["subnet_held"], "though the amount fits");
    }
}
