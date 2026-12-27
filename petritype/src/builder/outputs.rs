//! What [`build`](super::NetBuilder::build) checks of each output arc's
//! declaration, and of each entry of an input arc's reach, which declares
//! what its transition function puts in a carried net in the same words:
//! how many tokens it carries, and whose, against its transition's input
//! arcs and, for an output arc, the function's type; and the forms the net
//! keeps of it. An entry of a reach states what its function removes there
//! too, in an input arc's words, checked on its own.

use crate::amount_arcs::AmountArcDoes;
use crate::arc::{AtMost, Declared, Does, Exact, OutputCount};
use crate::error::BuildError;
use crate::reach::{DeclaredRemoval, Reach};
use crate::transition::{Amount, OutputRule, TransitionSlot};
use crate::transition_fn::{Holds, Kind, Shape};

/// One output arc as the net keeps it: what it declares, and what landing
/// checks of it.
pub(super) struct Resolved {
    pub(super) count: OutputCount,
    pub(super) passes_on: Option<String>,
    pub(super) rule: OutputRule,
}

/// The fewest and the most tokens an arc allows whatever its firing took,
/// where they are numbers: `None` for a least or a most read from an arc
/// of every token, and for a most of any.
type Fixed = (Option<u32>, Option<u32>);

/// Checks each output arc of `slot` in order, and gives the forms the net
/// keeps of them: the first arc that declares what no firing can keep to,
/// names an arc that does not take, or does not fit what the transition
/// function's type gives, is refused. `shapes` is empty for a function
/// whose type tells nothing per arc.
pub(super) fn resolve(
    slot: &TransitionSlot,
    declared: &[Declared],
    shapes: &[Shape],
) -> Result<Vec<Resolved>, BuildError> {
    let told = shapes.len() == declared.len();
    declared
        .iter()
        .enumerate()
        .map(|(at, declared)| {
            let arc = Arc {
                slot,
                name: &slot.output_names[at],
                reach: None,
            };
            let resolved = arc.resolve(declared)?;
            if told {
                arc.fits(declared, &resolved, shapes[at])?;
            }
            Ok(resolved)
        })
        .collect()
}

/// Checks the reach of each input arc of `slot` in order, entry by entry,
/// and gives what the landing checks of what each puts: the first entry that
/// names its place a second time, declares what no firing can keep to,
/// names an arc that does not take, or follows an input arc or passes on
/// where its own arc takes other than exactly one token, is refused. A name
/// alone puts any number of new tokens, none included, and an entry that
/// states a removal and no put puts none.
pub(super) fn resolve_reaches(slot: &TransitionSlot) -> Result<Vec<Vec<OutputRule>>, BuildError> {
    let any = OutputRule {
        at_least: Amount::Number(0),
        at_most: None,
        passes_on: None,
    };
    let none = OutputRule {
        at_least: Amount::Number(0),
        at_most: Some(Amount::Number(0)),
        passes_on: None,
    };
    slot.reaches
        .iter()
        .enumerate()
        .map(|(at, reaches)| {
            reaches
                .iter()
                .enumerate()
                .map(|(entry, reach)| {
                    let arc = Arc {
                        slot,
                        name: &slot.input_names[at],
                        reach: Some(&reach.place),
                    };
                    if reaches[..entry]
                        .iter()
                        .any(|other| other.place == reach.place)
                    {
                        return Err(arc.invalid(String::from(
                            "names it twice: a reach names each place once, with what the \
                             transition function puts there",
                        )));
                    }
                    arc.removal(reach.declared_removal())?;
                    if reach.puts_unstated() {
                        return Ok(if reach.removes.is_some() { none } else { any });
                    }
                    let resolved = arc.resolve(reach.declared())?;
                    arc.takes_one(at, reach, &resolved)?;
                    Ok(resolved.rule)
                })
                .collect()
        })
        .collect()
}

/// Per input arc of `slot`, whether every token it takes is passed on, as
/// the declarations guarantee: an arc that takes and that an output arc
/// passes on declaring no count, least or most, or that an entry of the
/// reach of a whole arc so passes on. The least set closed under the two,
/// so that entries that only pass each other on make no arc whole. An arc
/// that reads is never whole, and a fixed number, though it may equal what
/// the arc takes, does not count. `declared` is each output arc's
/// declaration, in order.
pub(super) fn whole_arcs(slot: &TransitionSlot, declared: &[Declared]) -> Vec<bool> {
    let bare = |declared: &Declared| {
        declared.count.is_none() && declared.at_least.is_none() && declared.at_most.is_none()
    };
    let passed = |declared: &Declared| {
        let name = declared.passes_on.as_deref().filter(|_| bare(declared))?;
        let at = slot.input_names.iter().position(|each| each == name)?;
        slot.inputs[at].1.consumes().then_some(at)
    };
    let mut whole = vec![false; slot.inputs.len()];
    for at in declared.iter().filter_map(passed) {
        whole[at] = true;
    }
    loop {
        let more: Vec<usize> = slot
            .reaches
            .iter()
            .enumerate()
            .filter(|&(arc, _)| whole[arc])
            .flat_map(|(_, reaches)| reaches.iter().filter_map(|reach| passed(reach.declared())))
            .filter(|&at| !whole[at])
            .collect();
        if more.is_empty() {
            return whole;
        }
        for at in more {
            whole[at] = true;
        }
    }
}

/// One output arc, or one entry of an input arc's reach, being checked, for
/// the messages.
struct Arc<'a> {
    slot: &'a TransitionSlot,
    /// The output arc's name, or the input arc's whose reach it is.
    name: &'a str,
    /// For an entry of a reach, the place it names.
    reach: Option<&'a str>,
}

impl Arc<'_> {
    fn invalid(&self, why: String) -> BuildError {
        match self.reach {
            None => BuildError::InvalidOutputCount {
                transition: self.slot.name.clone(),
                arc: self.name.to_owned(),
                why,
            },
            Some(place) => BuildError::InvalidReach {
                transition: self.slot.name.clone(),
                arc: self.name.to_owned(),
                place: place.to_owned(),
                why,
            },
        }
    }

    /// What it is, and what it does with tokens, in a message.
    fn words(&self) -> (&'static str, &'static str) {
        match self.reach {
            None => ("an arc", "carry"),
            Some(_) => ("a reach", "put"),
        }
    }

    /// Refuses an entry of the reach of the input arc at `at` whose number
    /// follows an input arc, or that passes on, where that arc takes other
    /// than exactly one token: with several nets taken, as many as an arc
    /// took could be met for each only by chance.
    fn takes_one(&self, at: usize, reach: &Reach, resolved: &Resolved) -> Result<(), BuildError> {
        if resolved.count.names().is_none() && resolved.passes_on.is_none() {
            return Ok(());
        }
        let takes = match self.slot.inputs[at].1.count.weight() {
            Some(1) => return Ok(()),
            Some(count) => format!("{count} tokens"),
            None => String::from("every token its filter accepts"),
        };
        let declares = match &reach.passes_on {
            Some(passed) => format!("passes on {passed}"),
            None => format!("declares {}", resolved.count),
        };
        Err(self.invalid(format!(
            "{declares}: a reach's number follows an input arc, or passes on, only where its own arc takes exactly one token, and {:?} takes {takes}",
            self.name
        )))
    }

    /// What a reach states of what its transition function removes, checked
    /// on its own: an exact number of 1 or more alone, or a range whose
    /// most, a number, is 1 or more and not below its least.
    fn removal(&self, declared: &DeclaredRemoval) -> Result<(), BuildError> {
        if declared.exactly.is_some() && (declared.at_least.is_some() || declared.at_most.is_some())
        {
            return Err(self.invalid(String::from(
                "states an exact removal with a least or a most: state removes alone for an \
                 exact number, or a range with removes_at_least and removes_at_most or \
                 removes_at_most_any",
            )));
        }
        if declared.exactly == Some(0) {
            return Err(self.invalid(String::from(
                "states removes(0): a removal is 1 or more, and an entry where the transition \
                 function removes no token states no removal",
            )));
        }
        if declared.at_most == Some(Some(0)) {
            return Err(self.invalid(String::from(
                "states removes_at_most(0): a removal's most is 1 or more, or any, and an entry \
                 where the transition function removes no token states no removal",
            )));
        }
        if let (Some(least), Some(Some(most))) = (declared.at_least, declared.at_most)
            && least > most
        {
            return Err(self.invalid(format!(
                "states a removal of {least}..{most}, a least above its most: no firing can keep \
                 to it"
            )));
        }
        Ok(())
    }

    /// The count and the input arc passed on, checked against each other
    /// and against the input arcs they name.
    fn resolve(&self, declared: &Declared) -> Result<Resolved, BuildError> {
        let (what, does) = self.words();
        if declared.count == Some(Exact::Number(0)) {
            let none = match self.reach {
                None => "",
                Some(_) => {
                    "puts no token states only what the transition function removes there, and one \
                     that "
                }
            };
            return Err(self.invalid(format!(
                "declares a count of 0: a count is 1 or more, and {what} that {none}may {does} \
                 no token declares a range, at_least(0) with at_most, at_most_any or \
                 at_most_as_many_as"
            )));
        }
        // An output arc that never carries a token is no arc; an entry whose
        // transition function puts no token there states only what it
        // removes.
        if declared.at_most == Some(AtMost::Number(0)) {
            return Err(self.invalid(String::from(match self.reach {
                None => {
                    "declares a most of 0: a most is 1 or more, since an arc that never carries \
                     a token is no arc"
                }
                Some(_) => {
                    "declares a most of 0 for what the transition function puts: an entry where \
                     it puts no token states only what it removes, with removes, removes_at_least \
                     or removes_at_most"
                }
            })));
        }
        if declared.count.is_some() && (declared.at_least.is_some() || declared.at_most.is_some()) {
            return Err(self.invalid(String::from(
                "declares an exact count with a least or a most: declare count or as_many_as \
                 alone for an exact number, or a range with at_least and a most",
            )));
        }
        let count = match (&declared.count, &declared.at_most, &declared.passes_on) {
            (Some(Exact::Number(count)), _, _) => OutputCount::Exactly(*count),
            (Some(Exact::AsManyAs(arc)), _, _) => OutputCount::AsManyAs(arc.clone()),
            (None, Some(most), _) => OutputCount::Range {
                at_least: declared.at_least.unwrap_or(0),
                at_most: most.clone(),
            },
            (None, None, Some(passed)) => match declared.at_least {
                Some(least) => OutputCount::Range {
                    at_least: least,
                    at_most: AtMost::AsManyAs(passed.clone()),
                },
                None => OutputCount::AsManyAs(passed.clone()),
            },
            // A least alone on a reach: any number from it.
            (None, None, None) if self.reach.is_some() => OutputCount::Range {
                at_least: declared.at_least.unwrap_or(0),
                at_most: AtMost::Any,
            },
            (None, None, None) => match declared.at_least {
                Some(least) => {
                    return Err(self.invalid(format!(
                        "declares a least of {least} and no most: declare a most, a number \
                         (at_most), any (at_most_any), or as many as an input arc took \
                         (at_most_as_many_as)"
                    )));
                }
                None => OutputCount::ONE,
            },
        };
        let named = count.names().map(|name| self.taking(name)).transpose()?;
        let passes_on = declared
            .passes_on
            .as_deref()
            .map(|name| self.taking(name))
            .transpose()?;
        if let Some(passed) = &declared.passes_on
            && let Some(other) = count.names()
            && other != passed
        {
            return Err(self.invalid(format!(
                "passes on {passed} and declares {count}: a passed-on arc's number can follow \
                 only the arc it passes on, {passed}"
            )));
        }
        let (least, most) = self.fixed(&count);
        // A most that follows the arc passed on is what that arc takes, so a
        // least above it asks for more than there is to pass on.
        if let (Some(least), Some(most)) = (least, most)
            && least > most
            && (passes_on.is_none() || count.names().is_none())
        {
            return Err(self.invalid(format!(
                "declares {count}, a least above its most: no firing can keep to it"
            )));
        }
        // An arc of every token takes no more than its own most.
        if let Some(followed) = named.or(passes_on)
            && let Some(most) = self.slot.inputs[followed].1.at_most()
            && let Some(why) = crate::arc_limits::asks_more_than_it_follows(
                &count,
                &self.slot.input_names[followed],
                most,
            )
        {
            return Err(self.invalid(why));
        }
        if let Some(passed) = passes_on
            && let Some(took) = self.takes_a_number(passed)
            && [least, most]
                .into_iter()
                .flatten()
                .any(|number| number > took)
        {
            return Err(self.invalid(format!(
                "passes on {}, which takes {took}, and declares {count}: it cannot pass on more \
                 than that arc took. Declare {took} or fewer, or leave the number out to pass on \
                 all it took",
                self.slot.input_names[passed]
            )));
        }
        let amount = |at_most: &AtMost| match at_most {
            AtMost::Number(most) => Some(Amount::Number(*most)),
            AtMost::Any => None,
            AtMost::AsManyAs(_) => Some(Amount::Took(named.expect("a count that names an arc"))),
        };
        let (at_least, at_most) = match &count {
            OutputCount::Exactly(count) => (Amount::Number(*count), Some(Amount::Number(*count))),
            OutputCount::AsManyAs(_) => {
                let took = Amount::Took(named.expect("a count that names an arc"));
                (took, Some(took))
            }
            OutputCount::Range { at_least, at_most } => {
                (Amount::Number(*at_least), amount(at_most))
            }
        };
        Ok(Resolved {
            rule: OutputRule {
                at_least,
                at_most,
                passes_on,
            },
            passes_on: declared.passes_on.clone(),
            count,
        })
    }

    /// The index of the input arc named `name`, which must take.
    fn taking(&self, name: &str) -> Result<usize, BuildError> {
        let refused = |why: String| match self.reach {
            None => BuildError::OutputNamesNoTakingArc {
                transition: self.slot.name.clone(),
                arc: self.name.to_owned(),
                named: name.to_owned(),
                why,
            },
            Some(_) => self.invalid(format!("names {name:?}, {why}")),
        };
        let Some(at) = self.slot.input_names.iter().position(|input| input == name) else {
            let mut arcs = self.slot.amounts.iter().flat_map(|amounts| &amounts.arcs);
            let named = arcs.find(|arc| arc.name == name && arc.does.is_input());
            if let Some(arc) = named {
                let what = match arc.does {
                    AmountArcDoes::Take => "takes an amount and no tokens",
                    _ => "is of an amount and of no tokens",
                };
                return Err(refused(format!(
                    "which {what}: a number of tokens follows no amount"
                )));
            }
            return Err(refused(String::from(
                "which is no input arc of its transition",
            )));
        };
        let kind = self.slot.inputs[at].1;
        if kind.does != Does::Take {
            let written = kind.written();
            let article = if written.starts_with('I') { "an" } else { "a" };
            return Err(refused(format!(
                "{article} {written}, which takes no token: only an arc that takes, a TakeArc or \
                 a ResetArc, is named"
            )));
        }
        Ok(at)
    }

    /// The number of tokens the input arc at `at` takes, if it takes a
    /// number rather than every token.
    fn takes_a_number(&self, at: usize) -> Option<u32> {
        self.slot.inputs[at].1.count.weight()
    }

    /// The least and the most `count` allows, where each is a number
    /// whatever a firing takes: as many as an arc that takes a number is
    /// that number.
    fn fixed(&self, count: &OutputCount) -> Fixed {
        let took = |name: &str| {
            let at = self
                .slot
                .input_names
                .iter()
                .position(|input| input == name)?;
            self.takes_a_number(at)
        };
        match count {
            OutputCount::Exactly(count) => (Some(*count), Some(*count)),
            OutputCount::AsManyAs(name) => (took(name), took(name)),
            OutputCount::Range { at_least, at_most } => (
                Some(*at_least),
                match at_most {
                    AtMost::Number(most) => Some(*most),
                    AtMost::Any => None,
                    AtMost::AsManyAs(name) => took(name),
                },
            ),
        }
    }

    /// Whether the transition function's type for this arc fits what it
    /// declares, where the type tells.
    fn fits(
        &self,
        declared: &Declared,
        resolved: &Resolved,
        shape: Shape,
    ) -> Result<(), BuildError> {
        let refused = |gives: &str, how: &str| BuildError::OutputDoesNotFit {
            transition: self.slot.name.clone(),
            arc: self.name.to_owned(),
            why: format!(
                "carries {}, and the transition function's type gives {gives}: {how}",
                resolved.count.carries(resolved.passes_on.as_deref())
            ),
        };
        let fixed = self.fixed(&resolved.count);
        // A batch firing gives the tokens of every time along each arc.
        let batch = self.slot.batch.is_some() && self.reach.is_none();
        match shape.holds {
            Holds::One | Holds::NoneOrOne if batch => {
                return Err(refused(
                    if shape.holds == Holds::One {
                        "exactly one token (`T`, `PassOn<T>`, `CarryOn<T>` or `Out<T>`)"
                    } else {
                        "none or one token (an `Option`)"
                    },
                    "the transition fires in batches, so its function gives a `Vec` along every \
                     output arc, the tokens of every time of the firing",
                ));
            }
            Holds::Several if batch => {}
            Holds::One if fixed != (Some(1), Some(1)) => {
                return Err(refused(
                    "exactly one token (`T`, `PassOn<T>`, `CarryOn<T>` or `Out<T>`)",
                    "return an `Option` for none or one, or a `Vec` for any number, or declare \
                     nothing on the arc for exactly one",
                ));
            }
            Holds::NoneOrOne if fixed != (Some(0), Some(1)) => {
                return Err(refused(
                    "none or one token (an `Option`)",
                    "declare at_most(1) on the arc, or return one token or a `Vec`",
                ));
            }
            Holds::Several if *declared == Declared::default() => {
                return Err(refused(
                    "any number of tokens (a `Vec`)",
                    "declare how many on the arc: a count, as_many_as, or a range with a most",
                ));
            }
            _ => {}
        }
        match (shape.kind, &resolved.passes_on) {
            (Kind::New, Some(passed)) => Err(refused(
                "new tokens (`T` or `CarryOn<T>`, or an `Option` or a `Vec` of one)",
                &format!(
                    "pass on what {passed} took with `Lent::pass_on`, or send new tokens along an \
                     arc that does not pass on"
                ),
            )),
            // What is wrong first: the count may well fit.
            (Kind::PassedOn, None) => Err(BuildError::OutputDoesNotFit {
                transition: self.slot.name.clone(),
                arc: self.name.to_owned(),
                why: String::from(
                    "is given tokens the transition function passes on (its type gives \
                     `PassOn<T>`, or an `Option` or a `Vec` of one), and does not declare passing \
                     them on: declare it with passing_on(\"<input arc>\"), naming the input arc \
                     that took them, or have the function send new tokens",
                ),
            }),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Lent, Net, NetBuilder, Reach, ReadArc, TakeArc};

    /// An arc is whole where an output arc passes its tokens on with no
    /// number, or a reach of a whole arc does: a ferry passed on whole makes
    /// the bus its reach moves whole, and a ferry consumed does not. A count,
    /// a read, and reaches that only pass each other on make nothing whole.
    #[test]
    fn an_arc_is_whole_where_the_declarations_pass_on_every_token_it_takes() {
        let mut b = NetBuilder::new();
        let ferries = b.place_nested::<Net>("Ferries");
        let road = b.place_nested::<Net>("Road");
        let sunk = b.place::<u32>("Sunk");
        let deck = |passed: &str| [Reach::new("Deck").passing_on(passed)];
        let drive = b
            .transition(
                "Drive",
                (
                    TakeArc::new(road).named("bus"),
                    TakeArc::new(ferries).reaching(deck("bus")).named("ferry"),
                ),
                (ferries.named("ferry").passing_on("ferry"),),
                |_: Lent<Net>, ferry: Lent<Net>| (ferry.pass_on(),),
            )
            .id();
        let sink = b
            .transition(
                "Sink",
                (
                    TakeArc::new(road).named("bus"),
                    TakeArc::new(ferries).reaching(deck("bus")).named("ferry"),
                ),
                (sunk.named("sunk"),),
                |_: Lent<Net>, _: Lent<Net>| (1u32,),
            )
            .id();
        let swap = b
            .transition(
                "Swap",
                (
                    TakeArc::new(ferries).reaching(deck("b")).named("a"),
                    TakeArc::new(ferries).reaching(deck("a")).named("b"),
                ),
                (sunk.named("sunk"),),
                |_: Lent<Net>, _: Lent<Net>| (1u32,),
            )
            .id();
        let counted = b
            .transition(
                "Counted",
                (TakeArc::new(road).named("m"),),
                (ferries.named("m").passing_on("m").count(1),),
                |m: Lent<Net>| (m.pass_on(),),
            )
            .id();
        let peek = b
            .transition(
                "Peek",
                (ReadArc::new(road).named("m"),),
                (sunk.named("sunk"),),
                |_: &Net| (1u32,),
            )
            .id();
        let net = b.build().unwrap();
        let whole =
            |transition: crate::TransitionId| net.transitions[transition.0 as usize].whole.clone();
        assert_eq!(whole(drive), [true, true]);
        assert_eq!(whole(sink), [false, false]);
        assert_eq!(whole(swap), [false, false]);
        assert_eq!(whole(counted), [false]);
        assert_eq!(whole(peek), [false]);
    }
}
