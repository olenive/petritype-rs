//! The one ordered check of a load (`rules/from-outside.md` 13): of a
//! marking into a net that lives ([`Net::import_marking`]), of a saved form
//! into one ([`Net::load_saved`]) or as a net is restored, and of a
//! subnet's saved form within any of them, at any depth.
//!
//! A load is checked whole before anything changes, each designer's function
//! asked once. A refused one asks nothing more, and tells every reason that
//! holds, in the order of a refused write's
//! ([`outside`](crate::outside)): the forms of a net of another template or
//! built otherwise, what the form names that is not there and what it leaves
//! out, told alone; what is given; the net's definition; the
//! places' capacities; the firings under way. A subnet's reason is told
//! within its subnet place, as [`NetError::CannotLoadSubnet`].

use std::collections::{BTreeSet, VecDeque};

use serde_json::{Map, Value};

use crate::duplicate::{Copied, CopiedPlace, CopiedToken, join_carried};
use crate::encapsulated::{IMPORT, LOAD};
use crate::error::{CommandError, EncapsulatedRefusal, NetError, PathStep, no_key_words};
use crate::ids::{PlaceId, TransitionId};
use crate::marking::Marking;
use crate::nested::forget_inner_events;
use crate::net::{CheckedToken, Net};
use crate::outside::Way;
use crate::param::ParamSlot;
use crate::place::{ErasedToken, PlaceMeta, PlaceSlot, count_u32};
use crate::quantity_place::AnyAmount;
use crate::read_back::Order;
use crate::template::landed_counts;
use crate::transition::Counts;

/// The keys a saved form has, those it must give first: what `Serialize`
/// for [`Net`] writes.
const SAVED_KEYS: [&str; 8] = [
    "template",
    "marking",
    "params",
    "switched_on",
    "autonomous",
    "counts",
    BUILT_WITH,
    HIGHEST_FIRING,
];

/// The key under which a saved form gives what its net was built with, where
/// it is not what `params` gives.
pub(crate) const BUILT_WITH: &str = "built_with";

/// The key under which a saved form gives the highest number its net has given
/// a firing.
const HIGHEST_FIRING: &str = "highest_firing";

/// What a load gives one net: a saved form's parts, as they were given.
pub(crate) struct Form<'a> {
    /// The template it names, where it is a saved form: `null` names none.
    template: Option<Option<&'a Value>>,
    /// Whether it must name one, as a subnet's entry does.
    names_template: bool,
    marking: Marked<'a>,
    params: Option<&'a Value>,
    /// What its net was built with, where the form gives it.
    built_with: Option<&'a Value>,
    switched_on: Option<&'a Value>,
    autonomous: Option<&'a Value>,
    counts: Option<&'a Value>,
    highest_firing: Option<&'a Value>,
    /// The keys it gives that no saved form has, in order.
    unknown: BTreeSet<&'a str>,
}

/// The marking of a [`Form`].
#[derive(Clone, Copy)]
enum Marked<'a> {
    /// Of a subnet the marking around it does not mention: every place empty.
    LeftOut,
    Whole(&'a Marking),
    /// As a saved form gives it, `None` where it leaves it out.
    Json(Option<&'a Value>),
}

impl<'a> Marked<'a> {
    /// The places it names.
    fn names(self) -> Vec<&'a str> {
        match self {
            Marked::Whole(marking) => marking.names().collect(),
            Marked::Json(Some(Value::Object(places))) => {
                places.keys().map(String::as_str).collect()
            }
            _ => Vec::new(),
        }
    }

    /// What it gives a place, none where it does not name it.
    fn entry(self, place: &str) -> Option<&'a Value> {
        match self {
            Marked::Whole(marking) => marking.entry(place),
            Marked::Json(Some(Value::Object(places))) => places.get(place),
            _ => None,
        }
    }

    /// The tokens it gives a place, none where it does not name it; or what
    /// it gives that is no list.
    fn get(self, place: &str) -> Option<Result<&'a [Value], &'a Value>> {
        self.entry(place).map(|given| match given {
            Value::Array(tokens) => Ok(tokens.as_slice()),
            other => Err(other),
        })
    }

    /// Whether it is a marking, one that names what it leaves out, or one a saved
    /// form leaves out itself, and so all of it: not one that is malformed.
    fn is_one(self) -> bool {
        match self {
            Marked::LeftOut | Marked::Whole(_) => true,
            Marked::Json(marking) => marking.is_none_or(Value::is_object),
        }
    }

    /// The saved form it gives a subnet place: a list of one object; `None`
    /// for anything else.
    fn subnet(self, place: &str) -> Option<&'a Map<String, Value>> {
        match self.get(place) {
            Some(Ok([Value::Object(form)])) => Some(form),
            _ => None,
        }
    }
}

impl<'a> Form<'a> {
    /// A marking alone, which sets nothing else of its net.
    pub(crate) fn of_marking(marking: &'a Marking) -> Form<'a> {
        Form::unsaved(Marked::Whole(marking))
    }

    /// The saved form of a net that is built by now, which need not say by
    /// what template.
    pub(crate) fn of_saved(form: &'a Map<String, Value>) -> Form<'a> {
        Form {
            template: Some(form.get("template").filter(|given| !given.is_null())),
            names_template: false,
            marking: Marked::Json(form.get("marking")),
            params: form.get("params"),
            built_with: form.get(BUILT_WITH),
            switched_on: form.get("switched_on"),
            autonomous: form.get("autonomous"),
            counts: form.get("counts"),
            highest_firing: form.get(HIGHEST_FIRING),
            unknown: form
                .keys()
                .map(String::as_str)
                .filter(|key| !SAVED_KEYS.contains(key))
                .collect(),
        }
    }

    /// The saved form that a marking gives a subnet.
    fn of_entry(form: &'a Map<String, Value>) -> Form<'a> {
        Form {
            names_template: true,
            ..Form::of_saved(form)
        }
    }

    /// The refusal of each key that no saved form has.
    fn no_such_keys(&self) -> impl Iterator<Item = CommandError> {
        self.unknown
            .iter()
            .map(|key| malformed(key, no_key_words(key)))
    }

    /// The refusal of a saved form for the keys it leaves out, if any; its
    /// `counts`, what its net was built with and the highest number its net
    /// has given a firing it may leave out.
    fn keys_left_out(&self) -> Option<CommandError> {
        let marking = match self.marking {
            Marked::Json(marking) => marking,
            Marked::LeftOut | Marked::Whole(_) => return None,
        };
        let given = [
            self.template.flatten().is_some() || !self.names_template,
            marking.is_some(),
            self.params.is_some(),
            self.switched_on.is_some(),
            self.autonomous.is_some(),
        ];
        let left_out = SAVED_KEYS.iter().zip(given).filter(|(_, given)| !given);
        incomplete("keys", left_out.map(|(key, _)| (*key).to_owned()).collect())
    }

    fn unsaved(marking: Marked<'a>) -> Form<'a> {
        Form {
            template: None,
            names_template: false,
            marking,
            params: None,
            built_with: None,
            switched_on: None,
            autonomous: None,
            counts: None,
            highest_firing: None,
            unknown: BTreeSet::new(),
        }
    }
}

/// A form decoded for one net, ready to go in: what [`Net::judge_load`]
/// makes and [`Net::load`] carries out.
pub(crate) struct DecodedForm {
    pub(crate) marking: Decoded,
    /// The parameters, by the index of each one's slot.
    pub(crate) params: Vec<(usize, ErasedToken)>,
    pub(crate) switched_on: Vec<(TransitionId, bool)>,
    /// Whether the nets of each place are autonomous, by the place's index.
    pub(crate) autonomous: Vec<(usize, bool)>,
    /// What has been fired, or `None` to leave it as it is, where the form is
    /// no saved one.
    pub(crate) fired: Option<Fired>,
}

/// What a saved form says of the firings of its net.
pub(crate) struct Fired {
    /// Every transition's counts, in declaration order.
    pub(crate) counts: Vec<Counts>,
    /// The highest number given to a firing, whatever became of it; 0 for
    /// none.
    pub(crate) highest: u64,
}

/// A marking decoded for one net.
#[derive(Default)]
pub(crate) struct Decoded {
    /// Every place's incoming tokens, in id order, each with the key values
    /// worked out for it: empty for a port's place and for a subnet place.
    pub(crate) tokens: Vec<Vec<CheckedToken>>,
    /// The number of each quantitative place, by its index.
    pub(crate) numbers: Vec<(usize, AnyAmount)>,
    /// What goes into each subnet, by the index of its subnet place.
    pub(crate) subnets: Vec<(usize, DecodedForm)>,
}

/// What refuses a load alone, before anything it gives is decoded, in the
/// order told.
#[derive(Default)]
struct Misfits {
    /// The forms saved from another template than built their nets, or from
    /// a net it built otherwise.
    others: Vec<CommandError>,
    /// The names it gives that are not there.
    absent: Vec<CommandError>,
    /// The entries that are no list of tokens, or no number, as their place
    /// is: malformed parts, told here only where a number is left out.
    unfit: Vec<CommandError>,
    /// Whether a number is.
    no_number: bool,
    left_out: Vec<CommandError>,
}

impl Misfits {
    /// Adds what is told alone of the form of the subnet of `place`.
    fn within(&mut self, place: PlaceId, name: &str, inner: Misfits) {
        let within = |why| in_subnet(place, name, why);
        self.others.extend(inner.others.into_iter().map(within));
        self.absent.extend(inner.absent.into_iter().map(within));
        self.unfit.extend(inner.unfit.into_iter().map(within));
        self.no_number |= inner.no_number;
        self.left_out.extend(inner.left_out.into_iter().map(within));
    }
}

/// What refuses a load, by kind, as it is found.
#[derive(Default)]
struct Found {
    tokens: Vec<CommandError>,
    keys: Vec<CommandError>,
    nets: Vec<CommandError>,
    params: Vec<CommandError>,
    /// The switches, which places are autonomous, and the counts.
    counts: Vec<CommandError>,
    definition: Vec<CommandError>,
    limits: Vec<CommandError>,
}

impl Found {
    /// Adds what refuses the load of the subnet of `place`, in its turn.
    fn within(&mut self, place: PlaceId, name: &str, inner: Found) {
        for (all, inner) in [
            (&mut self.tokens, inner.tokens),
            (&mut self.keys, inner.keys),
            (&mut self.nets, inner.nets),
            (&mut self.params, inner.params),
            (&mut self.counts, inner.counts),
            (&mut self.definition, inner.definition),
            (&mut self.limits, inner.limits),
        ] {
            all.extend(
                inner
                    .into_iter()
                    .map(|reason| in_subnet(place, name, reason)),
            );
        }
    }
}

/// `why` the subnet of `place` does not load.
fn in_subnet(
    place: PlaceId,
    name: &str,
    why: impl Into<Box<dyn std::error::Error + Send + Sync>>,
) -> CommandError {
    CommandError::Net(NetError::CannotLoadSubnet {
        place,
        name: name.to_owned(),
        source: why.into(),
        also: Box::default(),
    })
}

/// The refusal of a token for `place` that does not read back.
fn unread_token(place: PlaceId, meta: &PlaceMeta, source: serde_json::Error) -> CommandError {
    CommandError::Net(NetError::InvalidToken {
        place,
        name: meta.name.clone(),
        expected: meta.type_name,
        source,
        also: Box::default(),
    })
}

/// A part of a saved form that is not of its shape.
fn malformed(what: &str, why: String) -> CommandError {
    CommandError::Net(NetError::MalformedSave {
        what: what.to_owned(),
        why,
        also: Box::default(),
    })
}

/// `reason`, why a parameter's name or value given under the key `part` is
/// refused, saying so where that is what the net was built with.
fn of_part(part: &str, reason: CommandError) -> CommandError {
    match part {
        BUILT_WITH => CommandError::InBuiltWith {
            source: Box::new(reason),
        },
        _ => reason,
    }
}

/// The refusal of a saved form for the names of `part` it leaves out, if any.
fn incomplete(part: &'static str, missing: Vec<String>) -> Option<CommandError> {
    (!missing.is_empty()).then(|| {
        CommandError::Net(NetError::IncompleteSave {
            part,
            missing,
            also: Box::default(),
        })
    })
}

/// Those of `names` that `part` of a form does not give: all where the form
/// leaves the part out, none where it is malformed.
fn not_in<'n>(part: Option<&Value>, names: impl Iterator<Item = &'n String>) -> Vec<String> {
    let given = part.map(Value::as_object);
    names
        .filter(|name| match given {
            None => true,
            Some(given) => given.is_some_and(|given| !given.contains_key(*name)),
        })
        .cloned()
        .collect()
}

/// What a JSON value is, in words.
fn a_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// The refusal of `entry`, what a marking gives the place in `slot`, one of
/// tokens or a quantitative one, where it is no list, or no number of the
/// place's type.
fn unfit_entry(slot: &PlaceSlot, entry: &Value) -> Option<CommandError> {
    let name = &slot.meta.name;
    let why = match slot.quantity.as_deref() {
        Some(quantity) => quantity.read(name, entry).err()?,
        None if entry.is_array() => return None,
        None => format!(
            "the tokens of {name:?} must be a list, not {}",
            a_kind(entry)
        ),
    };
    Some(malformed(name, why))
}

/// The keys of a part of a form that is an object.
fn keys(part: Option<&Value>) -> impl Iterator<Item = &String> {
    part.and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::keys)
}

/// The landed and failed firings an entry of `counts` says: both, whole
/// numbers from 0, and nothing else.
fn counts_of(entry: &Value) -> Option<Counts> {
    let entry = entry.as_object().filter(|entry| entry.len() == 2)?;
    let count = |name: &str| entry.get(name)?.as_u64();
    Some(landed_counts(count("landed")?, count("failed")?))
}

/// The highest number the net of a saved form has given a firing: what the
/// form gives, a whole number no less than the firings that `counts`, those it
/// gives, say landed or failed, each of which had one; or, where it gives
/// none, those.
fn decode_highest(given: Option<&Value>, counts: &[Counts], found: &mut Found) -> u64 {
    let ended = counts.iter().fold(0_u64, |sum, counts| {
        sum.saturating_add(counts.landed)
            .saturating_add(counts.failed)
    });
    let Some(given) = given else {
        return ended;
    };
    let why = match given.as_u64() {
        Some(highest) if highest >= ended => return highest,
        Some(highest) => {
            let (firings, each) = match ended {
                1 => ("firing", "which"),
                _ => ("firings", "each of which"),
            };
            format!(
                "highest_firing is {highest}, less than the {ended} {firings} that counts says \
                 landed or failed, {each} had a number of its own"
            )
        }
        None => format!(
            "highest_firing must be a whole number from 0, the highest number the saved net has \
             given a firing, not {given}"
        ),
    };
    found.counts.push(malformed(HIGHEST_FIRING, why));
    ended
}

impl Net {
    /// `form` decoded for this net, or every reason it is refused for, in
    /// order, with nothing changed.
    pub(crate) fn judge_load(&self, form: &Form<'_>) -> Result<DecodedForm, Vec<CommandError>> {
        let mut misfits = Misfits::default();
        self.not_there(form, &mut misfits);
        let mut alone = misfits.others;
        alone.extend(misfits.absent);
        if misfits.no_number {
            alone.extend(misfits.unfit);
        }
        alone.extend(misfits.left_out);
        if !alone.is_empty() {
            return Err(alone);
        }
        if let Some(unread) = self.never_decoded() {
            return Err(vec![unread]);
        }
        let mut found = Found::default();
        let decoded = self.decode_form(form, &mut found);
        let act = if form.template.is_some() {
            LOAD
        } else {
            IMPORT
        };
        self.judged(decoded, found, act)
    }

    /// The marking `copied` from the net this one is just made a copy of,
    /// decoded for this one, or every reason it is refused for, in the order of
    /// a load's.
    pub(crate) fn judge_copied(
        &self,
        copied: Copied<'_>,
    ) -> Result<DecodedForm, Vec<CommandError>> {
        let mut found = Found::default();
        let decoded = self.decode_copied(copied, &mut found);
        self.judged(decoded, found, LOAD)
    }

    /// `decoded`, or the reasons `found` that refuse it, with those of where
    /// this net stands and of the firings under way in it.
    fn judged(
        &self,
        decoded: DecodedForm,
        found: Found,
        act: &'static str,
    ) -> Result<DecodedForm, Vec<CommandError>> {
        let mut reasons = found.tokens;
        reasons.extend(found.keys);
        reasons.extend(found.nets);
        reasons.extend(found.params);
        reasons.extend(found.counts);
        reasons.extend(found.definition);
        reasons.extend(self.encapsulated_around(act));
        reasons.extend(found.limits);
        reasons.extend(self.under_a_load().into_iter().map(CommandError::Net));
        if reasons.is_empty() {
            Ok(decoded)
        } else {
            Err(reasons)
        }
    }

    /// [`judge_load`](Net::judge_load) of `saved`, a whole saved form as
    /// JSON.
    pub(crate) fn judge_saved(&self, saved: &Value) -> Result<DecodedForm, Vec<CommandError>> {
        if let Some(form) = saved.as_object() {
            return self.judge_load(&Form::of_saved(form));
        }
        let why = format!(
            "a saved net is an object with marking, params, switched_on, autonomous and counts, not {}",
            a_kind(saved)
        );
        let mut reasons = vec![malformed("a saved form", why)];
        reasons.extend(self.encapsulated_around(LOAD));
        reasons.extend(self.under_a_load().into_iter().map(CommandError::Net));
        Err(reasons)
    }

    /// The refusal of `act`, a load, for each encapsulated net around this
    /// one, the nearest first.
    fn encapsulated_around(&self, act: &'static str) -> Vec<CommandError> {
        let around = std::iter::successors(self.live_shield(), |shield| shield.outer.clone());
        let refused = around.map(|around| {
            CommandError::Net(NetError::EncapsulatedNet {
                net: self.display_name(),
                place: None,
                act,
                why: EncapsulatedRefusal::Around {
                    net: around.name.clone(),
                },
                also: Box::default(),
            })
        });
        refused.collect()
    }

    /// Adds to `found` what is told alone of `form`: each key that no saved
    /// form has, then each name it gives of what this net lacks, its
    /// parameters, those in `built_with`, transitions, places that hold nets
    /// and places, each kind in name order; what it leaves out ([`Net::left_out`]);
    /// and then its subnets', in the order of their places. Of a form saved
    /// from another template than built its net only the keys are looked at,
    /// and of one from a net built otherwise than it the names in `built_with`
    /// too: any other name would only repeat the difference.
    fn not_there(&self, form: &Form<'_>, found: &mut Misfits) {
        found.absent.extend(form.no_such_keys());
        if let Some(another) = self.another_template(form) {
            found.others.push(another.into());
            found.left_out.extend(form.keys_left_out());
            return;
        }
        if let Some(otherwise) = self.built_otherwise(form) {
            found.others.push(otherwise.into());
            found.absent.extend(self.no_such_params(BUILT_WITH, form));
            found.left_out.extend(form.keys_left_out());
            found.left_out.extend(self.not_built_with(form));
            return;
        }
        found.absent.extend(self.no_such_params("params", form));
        found.absent.extend(self.no_such_params(BUILT_WITH, form));
        let transitions: BTreeSet<&String> =
            keys(form.switched_on).chain(keys(form.counts)).collect();
        found.absent.extend(
            transitions
                .into_iter()
                .filter(|name| self.transition_named(name).is_none())
                .map(|name| CommandError::NoSuchTransitionName { name: name.clone() }),
        );
        let holding: BTreeSet<&String> = keys(form.autonomous).collect();
        found.absent.extend(
            holding
                .into_iter()
                .filter(|name| self.holds_nets_named(name).is_none())
                .map(|name| {
                    CommandError::Net(NetError::HoldsNoNets {
                        name: name.clone(),
                        also: Box::default(),
                    })
                }),
        );
        let places: BTreeSet<&str> = form.marking.names().into_iter().collect();
        found.absent.extend(
            places
                .into_iter()
                .filter(|name| self.place_named(name).is_none())
                .map(|name| {
                    CommandError::Net(NetError::UnknownPlace {
                        name: name.to_owned(),
                        also: Box::default(),
                    })
                }),
        );
        if form.template.is_some() {
            found.left_out.extend(form.keys_left_out());
            self.left_out(form, &mut found.left_out);
        }
        self.numbers_left_out(form, found);
        for (index, slot) in self.places.iter().enumerate() {
            let Some(subnet) = &slot.subnet else { continue };
            if subnet.net().template().is_none() {
                continue;
            }
            let place = PlaceId(index as u32);
            let name = &slot.meta.name;
            let mut inner = Misfits::default();
            let saved = match form.marking.subnet(name) {
                Some(saved) => Form::of_entry(saved),
                // A marking alone empties the subnets it does not mention,
                // and a number has no empty.
                None if form.template.is_none() && form.marking.entry(name).is_none() => {
                    let emptied = Form::unsaved(Marked::LeftOut);
                    subnet.net().not_there(&emptied, &mut inner);
                    found.within(place, name, inner);
                    continue;
                }
                None => continue,
            };
            subnet.net().not_there(&saved, &mut inner);
            found.within(place, name, inner);
        }
    }

    /// The refusal of `form` where it names another template than built this
    /// net: none where either has no name.
    fn another_template(&self, form: &Form<'_>) -> Option<NetError> {
        let saved = form.template.flatten()?.as_str()?;
        let built = self.template()?;
        (saved != built).then(|| NetError::SavedFromAnotherTemplate {
            saved: saved.to_owned(),
            built: built.to_owned(),
            also: Box::default(),
        })
    }

    /// The refusal of each name that the part `part` of `form`, its `params` or
    /// its `built_with`, gives of no parameter of this net, in name order.
    fn no_such_params<'f>(
        &self,
        part: &'static str,
        form: &Form<'f>,
    ) -> impl Iterator<Item = CommandError> {
        let given = match part {
            BUILT_WITH => form.built_with,
            _ => form.params,
        };
        let absent: BTreeSet<&String> = keys(given)
            .filter(|name| crate::param::param_slot_index(&self.params, name).is_none())
            .collect();
        absent
            .into_iter()
            .map(move |name| of_part(part, CommandError::NoSuchParamName { name: name.clone() }))
    }

    /// The refusal of `form` for the parameters whose values its `built_with`
    /// leaves out, if any: none where it gives no `built_with`.
    fn not_built_with(&self, form: &Form<'_>) -> Option<CommandError> {
        let given = Some(form.built_with?);
        let params = self.params.iter().map(|slot| &slot.name);
        incomplete(BUILT_WITH, not_in(given, params))
    }

    /// The refusal of `form` where this net, just built for it or one that
    /// lives, was built with another value of a parameter than it says: in
    /// its `built_with`, or, where it gives none, in its `params`. A net
    /// that no template built saves no `built_with`, so a form without one
    /// says nothing to it, and nor does a marking alone. One it leaves out,
    /// and a value that does not read or that no save keeps, are reasons of
    /// their own.
    fn built_otherwise(&self, form: &Form<'_>) -> Option<NetError> {
        let params = form.params.filter(|_| self.template().is_some());
        let built_with = form.built_with.or(params)?.as_object()?;
        let says_built_with = form.built_with.is_some() || form.template.flatten().is_some();
        self.built_with_another(says_built_with, |slot| {
            let value = (slot.form.from_json)(built_with.get(&slot.name)?.clone()).ok()?;
            let kept = (slot.form.not_kept)(&*value).is_none();
            kept.then(|| value.into())
        })
    }

    /// The refusal of this net where it was built with another value of a
    /// parameter than `said`, which gives none for one it does not say; and
    /// whether that is what the other net was built with, `says_built_with`.
    pub(crate) fn built_with_another(
        &self,
        says_built_with: bool,
        said: impl Fn(&ParamSlot) -> Option<ErasedToken>,
    ) -> Option<NetError> {
        let another = |slot: &&ParamSlot| {
            // A set's own order is no order.
            let same = |said: ErasedToken| (slot.form.same)(&*said, &*slot.built_with, Order::Any);
            said(slot).is_some_and(|said| !same(said))
        };
        let params = self.params.iter().filter(another);
        let params: Vec<String> = params.map(|slot| slot.name.clone()).collect();
        (!params.is_empty()).then(|| NetError::BuiltOtherwise {
            params,
            says_built_with,
            also: Box::default(),
        })
    }

    /// Adds to `found` what the saved `form` leaves out of what this net has,
    /// each kind in the order declared: its parameters, their values in what
    /// its net was built with, where it says that, the switches of its
    /// transitions, whether the nets of each place that holds nets are
    /// autonomous, and the
    /// entries of its subnet places. A part that is malformed leaves nothing
    /// out, and a subnet that no template built has no saved form to give: each
    /// is a reason of its own.
    fn left_out(&self, form: &Form<'_>, found: &mut Vec<CommandError>) {
        let params = self.params.iter().map(|slot| &slot.name);
        found.extend(incomplete("params", not_in(form.params, params)));
        found.extend(self.not_built_with(form));
        let transitions = self.transitions.iter().map(|slot| &slot.name);
        found.extend(incomplete(
            "switched_on",
            not_in(form.switched_on, transitions),
        ));
        let holding = self.places.iter().filter(|slot| slot.meta.holds_nets());
        let holding = holding.map(|slot| &slot.meta.name);
        found.extend(incomplete("autonomous", not_in(form.autonomous, holding)));
        if let Marked::Json(marking) = form.marking {
            let saved = |slot: &&PlaceSlot| {
                let subnet = slot.subnet.as_deref();
                subnet.is_some_and(|subnet| subnet.net().template().is_some())
            };
            let subnets = self.places.iter().filter(saved);
            let names = subnets.map(|slot| &slot.meta.name);
            found.extend(incomplete("marking", not_in(marking, names)));
        }
    }

    /// Adds to `found` the quantitative places whose numbers `form` leaves
    /// out, also where it is a marking alone, since a number has no empty; and
    /// each entry that is of the other kind of place.
    fn numbers_left_out(&self, form: &Form<'_>, found: &mut Misfits) {
        if !form.marking.is_one() {
            return;
        }
        let mut missing = Vec::new();
        for slot in &self.places {
            let name = &slot.meta.name;
            if slot.meta.window.is_some() || slot.subnet.is_some() {
                continue;
            }
            match form.marking.entry(name) {
                Some(entry) => found.unfit.extend(unfit_entry(slot, entry)),
                None if slot.quantity.is_some() => missing.push(name.clone()),
                None => {}
            }
        }
        found.no_number |= !missing.is_empty();
        found.left_out.extend(incomplete("numbers", missing));
    }

    /// The refusal of the first place, here or in a subnet, whose tokens no
    /// load could decode, whether or not the form mentions it.
    fn never_decoded(&self) -> Option<CommandError> {
        let own = self.places.iter().enumerate().find(|(_, slot)| {
            let of_tokens = slot.meta.window.is_none() && slot.subnet.is_none();
            of_tokens && slot.quantity.is_none() && slot.meta.from_json.is_none()
        });
        if let Some((index, slot)) = own {
            return Some(CommandError::NotSerializable {
                place: PlaceId(index as u32),
                name: slot.meta.name.clone(),
            });
        }
        self.places.iter().enumerate().find_map(|(index, slot)| {
            let subnet = slot.subnet.as_deref()?.net();
            subnet.template()?;
            let why = subnet.never_decoded()?;
            Some(in_subnet(PlaceId(index as u32), &slot.meta.name, why))
        })
    }

    /// `form`, which leaves out nothing it must give and whose names this
    /// net has, decoded at every depth; what refuses it is added to `found`.
    fn decode_form(&self, form: &Form<'_>, found: &mut Found) -> DecodedForm {
        if let Some(Some(template)) = form.template
            && !template.is_string()
        {
            let why = "a saved net names the template that rebuilds it";
            found.tokens.push(malformed("template", why.to_owned()));
        }
        let refused = found.params.len();
        let params = self.decode_params("params", form.params, found);
        // Together, as they are loaded; where one is refused, what refuses it
        // would be told of an arc that reads it too.
        if found.params.len() == refused {
            let values: Vec<_> = (params.iter().map(|(index, value)| (*index, value))).collect();
            let broken = self.unfit_for_arcs(&values);
            found
                .params
                .extend(broken.into_iter().map(CommandError::from));
        }
        // Judged as the parameters are; the net is built by now.
        self.decode_params(BUILT_WITH, form.built_with, found);
        let switched_on = self.decode_switches(form.switched_on, found);
        let autonomous = self.decode_autonomous(form.autonomous, found);
        let counts = self.decode_counts(form.counts, found);
        let highest = decode_highest(form.highest_firing, &counts, found);
        DecodedForm {
            // Its tokens find a template in this net's registry, and in
            // those of the nets around it.
            marking: self
                .templates
                .scope(|| self.decode_marking(form.marking, found)),
            params,
            switched_on,
            autonomous,
            fired: (form.template.is_some()).then_some(Fired { counts, highest }),
        }
    }

    /// The values `given` under the key `part`, by the index of each one's
    /// slot.
    fn decode_params(
        &self,
        part: &'static str,
        given: Option<&Value>,
        found: &mut Found,
    ) -> Vec<(usize, ErasedToken)> {
        let mut params = Vec::new();
        match given {
            None => {}
            Some(Value::Object(given)) => {
                for (name, value) in given {
                    let Some(index) = crate::param::param_slot_index(&self.params, name) else {
                        continue;
                    };
                    let slot = &self.params[index];
                    match (slot.form.from_json)(value.clone()) {
                        Ok(value) => match (slot.form.not_kept)(&*value) {
                            None => params.push((index, ErasedToken::from(value))),
                            Some(not_kept) => {
                                let refused = self.param_not_kept(name, not_kept);
                                found.params.push(of_part(part, refused.into()));
                            }
                        },
                        Err(source) => {
                            let refused = CommandError::InvalidParam {
                                param: name.clone(),
                                expected: slot.type_name,
                                source,
                            };
                            found.params.push(of_part(part, refused));
                        }
                    }
                }
            }
            Some(_) => found
                .params
                .push(malformed(part, format!("{part} must be an object"))),
        }
        params
    }

    fn decode_switches(
        &self,
        given: Option<&Value>,
        found: &mut Found,
    ) -> Vec<(TransitionId, bool)> {
        let shape = "switched_on must be an object of transition name to boolean";
        let mut switched_on = Vec::new();
        match given {
            None => {}
            Some(Value::Object(given)) => {
                for (name, value) in given {
                    match (self.transition_named(name), value) {
                        (Some(transition), Value::Bool(on)) => switched_on.push((transition, *on)),
                        _ => found.counts.push(malformed(
                            "switched_on",
                            format!("{shape}, not {value} for {name:?}"),
                        )),
                    }
                }
            }
            Some(_) => found
                .counts
                .push(malformed("switched_on", shape.to_owned())),
        }
        switched_on
    }

    /// The index of the place `name`, one that holds nets.
    fn holds_nets_named(&self, name: &str) -> Option<usize> {
        let index = self.place_named(name)?.0 as usize;
        self.places[index].meta.holds_nets().then_some(index)
    }

    fn decode_autonomous(&self, given: Option<&Value>, found: &mut Found) -> Vec<(usize, bool)> {
        let shape = "autonomous must be an object of place name to boolean";
        let mut autonomous = Vec::new();
        match given {
            None => {}
            Some(Value::Object(given)) => {
                for (name, value) in given {
                    match (self.holds_nets_named(name), value.as_bool()) {
                        (Some(place), Some(given)) => autonomous.push((place, given)),
                        _ => found.counts.push(malformed(
                            "autonomous",
                            format!("{shape}, not {value} for {name:?}"),
                        )),
                    }
                }
            }
            Some(_) => found.counts.push(malformed("autonomous", shape.to_owned())),
        }
        autonomous
    }

    /// Every transition's counts, in declaration order, those not given at
    /// zero.
    fn decode_counts(&self, given: Option<&Value>, found: &mut Found) -> Vec<Counts> {
        let shape = r#"counts must be an object of transition name to {"landed": n, "failed": n}"#;
        let mut counts = vec![Counts::default(); self.transitions.len()];
        match given {
            None => {}
            Some(Value::Object(given)) => {
                for (name, entry) in given {
                    match (self.transition_named(name), counts_of(entry)) {
                        (Some(transition), Some(saved)) => counts[transition.0 as usize] = saved,
                        _ => found.counts.push(malformed(
                            "counts",
                            format!("{shape}, not {entry} for {name:?}"),
                        )),
                    }
                }
            }
            Some(_) => found.counts.push(malformed("counts", shape.to_owned())),
        }
        counts
    }

    fn decode_marking(&self, marking: Marked<'_>, found: &mut Found) -> Decoded {
        if let Marked::Json(Some(given)) = marking
            && !given.is_object()
        {
            let given = a_kind(given);
            found.tokens.push(malformed(
                "marking",
                format!("a marking is an object of place name to list of tokens, not {given}"),
            ));
        }
        let mut decoded = Decoded::default();
        for (index, slot) in self.places.iter().enumerate() {
            let place = PlaceId(index as u32);
            let mut tokens = Vec::new();
            if let Some(subnet) = &slot.subnet {
                let form = self.decode_subnet(place, subnet.net(), marking, found);
                decoded.subnets.extend(form.map(|form| (index, form)));
            } else if slot.meta.window.is_none() {
                // A port's tokens come in with its subnet's marking.
                let name = &slot.meta.name;
                let entry = marking.entry(name);
                if let Some(refused) = entry.and_then(|entry| unfit_entry(slot, entry)) {
                    found.tokens.push(refused);
                } else if let (Some(quantity), Some(entry)) = (slot.quantity.as_deref(), entry) {
                    let number = quantity.read(name, entry).expect("looked at just now");
                    let refused = quantity.refuses(place, name, number);
                    found.limits.extend(refused.map(CommandError::Net));
                    decoded.numbers.push((index, number));
                } else if let Some(Ok(given)) = marking.get(name) {
                    tokens = self.decode_tokens(place, given, found);
                }
            }
            decoded.tokens.push(tokens);
        }
        decoded
    }

    /// What `marking` gives the subnet of `place`, decoded for it: its saved
    /// form, or, not mentioned, the empty marking with nothing else to set.
    fn decode_subnet(
        &self,
        place: PlaceId,
        subnet: &Net,
        marking: Marked<'_>,
        found: &mut Found,
    ) -> Option<DecodedForm> {
        let name = &self.places[place.0 as usize].meta.name;
        if subnet.template().is_none() {
            found
                .definition
                .push(CommandError::Net(NetError::SubnetNotSaved {
                    place,
                    name: name.clone(),
                    also: Box::default(),
                }));
            return None;
        }
        let form = match (marking.get(name), marking.subnet(name)) {
            (None, _) => Form::unsaved(Marked::LeftOut),
            (Some(_), Some(saved)) => Form::of_entry(saved),
            (Some(_), None) => {
                found.tokens.push(malformed(
                    name,
                    format!(
                        "the entry of subnet place {name:?} is a list of one, its subnet in its \
                         saved form"
                    ),
                ));
                return None;
            }
        };
        let mut inner = Found::default();
        let decoded = subnet.decode_form(&form, &mut inner);
        found.within(place, name, inner);
        Some(decoded)
    }

    /// The tokens `given` to `place` as JSON, each with its key values.
    fn decode_tokens(
        &self,
        place: PlaceId,
        given: &[Value],
        found: &mut Found,
    ) -> Vec<CheckedToken> {
        let meta = &self.places[place.0 as usize].meta;
        let Some(from_json) = meta.from_json else {
            return Vec::new();
        };
        let mut tokens: Vec<ErasedToken> = Vec::with_capacity(given.len());
        for value in given {
            match from_json(value.clone()) {
                Ok(token) => {
                    let mut token = token.into();
                    // What its nets logged while they were being rebuilt is
                    // setup, as for a seed (DESIGN §9).
                    if let Some(nested) = meta.nested {
                        forget_inner_events(nested, &mut token);
                    }
                    tokens.push(token);
                }
                Err(source) => found.tokens.push(unread_token(place, meta, source)),
            }
        }
        self.checked_tokens(place, tokens, given.len(), found)
    }

    /// What `copied` gives this net, of the shape of the net it was copied
    /// from, place by place.
    fn decode_copied(&self, copied: Copied<'_>, found: &mut Found) -> DecodedForm {
        // As a load's: a token's nets find their templates in this net's
        // registry, and in those of the nets around it.
        let marking = self.templates.scope(|| {
            let mut decoded = Decoded::default();
            for (index, given) in copied.0.into_iter().enumerate() {
                let place = PlaceId(index as u32);
                let slot = &self.places[index];
                let mut tokens = Vec::new();
                match given {
                    CopiedPlace::Window => {}
                    CopiedPlace::Number(number) => decoded.numbers.push((index, number)),
                    CopiedPlace::Subnet(given) => {
                        let subnet = slot.subnet.as_deref().expect("of the same shape");
                        let mut inner = Found::default();
                        let form = subnet.net().decode_copied(given, &mut inner);
                        found.within(place, &slot.meta.name, inner);
                        decoded.subnets.push((index, form));
                    }
                    CopiedPlace::Tokens(given) => {
                        tokens = self.decode_copied_tokens(place, given, found);
                    }
                }
                decoded.tokens.push(tokens);
            }
            decoded
        });
        DecodedForm {
            marking,
            params: Vec::new(),
            switched_on: Vec::new(),
            autonomous: Vec::new(),
            fired: None,
        }
    }

    /// The tokens `given` to `place` of a copy, each with its key values.
    fn decode_copied_tokens(
        &self,
        place: PlaceId,
        given: Vec<CopiedToken<'_>>,
        found: &mut Found,
    ) -> Vec<CheckedToken> {
        let meta = &self.places[place.0 as usize].meta;
        let count = given.len();
        let mut tokens = Vec::with_capacity(count);
        for token in given {
            let (mut token, saved_of) = match token {
                CopiedToken::Copied(token) => (token, None),
                CopiedToken::Saved(form, of) => {
                    let from_json = meta.from_json.expect("it wrote the form");
                    match from_json(form) {
                        Ok(token) => (ErasedToken::from(token), Some(of)),
                        Err(source) => {
                            found.tokens.push(unread_token(place, meta, source));
                            continue;
                        }
                    }
                }
            };
            if let Some(nested) = meta.nested {
                forget_inner_events(nested, &mut token);
            }
            if let Some(original) = saved_of {
                join_carried(meta.nested, &mut token, original);
            }
            tokens.push(token);
        }
        self.checked_tokens(place, tokens, count, found)
    }

    /// `tokens`, decoded for `place` of the `given` it is to hold, each with
    /// its key values; what refuses one is added to `found`.
    fn checked_tokens(
        &self,
        place: PlaceId,
        tokens: Vec<ErasedToken>,
        given: usize,
        found: &mut Found,
    ) -> Vec<CheckedToken> {
        let slot = &self.places[place.0 as usize];
        let meta = &slot.meta;
        // Every key and every net's reach asked here, once, as a write asks
        // them, and kept to go in with the token.
        let mut refused = Vec::new();
        let keys: Vec<_> = tokens
            .iter()
            .map(|token| self.each_key(place, meta, &**token, &mut refused))
            .collect();
        found
            .keys
            .extend(refused.into_iter().map(CommandError::Net));
        if let Some(nested) = meta.nested {
            for token in &tokens {
                self.reach_reasons(place, &(nested.nets)(&**token), &mut |refused| {
                    found.nets.push(CommandError::Net(refused));
                });
            }
        }
        // The tokens given alone: the marking is replaced whole, and what
        // firings hold there is refused for each of them. A load restores a
        // place below its minimum.
        if let Some(capacity) = meta.capacity
            && given > capacity as usize
        {
            let present = count_u32(slot.tokens.len());
            found.limits.push(CommandError::Net(NetError::PlaceFull {
                place,
                name: meta.name.clone(),
                capacity,
                held: present,
                present,
                adding: count_u32(given).saturating_sub(present),
                also: Box::default(),
            }));
        }
        tokens.into_iter().zip(keys).collect()
    }

    /// The refusal of a load of this net for each firing under way that would
    /// land, or launch, into the marking loaded, or in a net the load throws
    /// away: this net's own first, then its subnets', level by level, each
    /// with those of the nets its tokens carry, at rest or taken, places in
    /// order.
    fn under_a_load(&self) -> Vec<NetError> {
        let mut found = Vec::new();
        let mut add = |path: Vec<PathStep>, firing: crate::outside::Found<'_>| {
            found.push(self.under_way(path, firing));
        };
        for firing in self.under_way_of(|_| true) {
            add(Vec::new(), firing);
        }
        // Each subnet that a function, a thread or a loan of a firing that has ended reads.
        let mut refused = Vec::new();
        let mut levels = VecDeque::from([(Vec::new(), self)]);
        while let Some((path, net)) = levels.pop_front() {
            net.each_inside(&mut |inside| {
                let path = || -> Vec<PathStep> {
                    path.iter().cloned().chain([inside.step.clone()]).collect()
                };
                if let PathStep::Subnet { place } = inside.step {
                    // A firing under way that holds it is told already, by its own net.
                    let left = net.holding_subnet(place).into_iter();
                    refused.extend(
                        left.filter(|held| {
                            matches!(held, NetError::SubnetHeld { kept: Some(_), .. })
                        }),
                    );
                    for firing in inside.net.under_way_of(|_| true) {
                        add(path(), firing);
                    }
                    let subnet = net.subnet(place).expect("a subnet place holds its subnet");
                    levels.push_back((path(), subnet));
                } else {
                    Way::to(inside.net).each_under_way(&mut |way, firing| {
                        let mut path = path();
                        path.extend(way.steps());
                        add(path, firing);
                    });
                }
            });
        }
        found.extend(refused);
        found
    }

    /// [`NetError::InFlight`] for `firing`, in the net `path` leads to.
    fn under_way(&self, path: Vec<PathStep>, firing: crate::outside::Found<'_>) -> NetError {
        use crate::transition::UnderWay;
        NetError::InFlight {
            transition: firing.transition,
            name: firing.name.to_owned(),
            firing: firing.firing,
            names: self.way_names(&path),
            path,
            reserved: firing.state == UnderWay::Reserved,
            between_tries: firing.state == UnderWay::BetweenTries,
            also: Box::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    //! How a load of a net with a quantitative place is judged and carried
    //! out.

    use serde_json::json;

    use super::*;
    use crate::quantity_place::{AnyAmount, AnyLevel};
    use crate::{Lent, NetBuilder, Params, TakeArc, Templates};

    /// `Taverns` over a cellar: `Guests`, `Cellar` with `Keg`, `Orders` and
    /// `Till`, and `Takings`.
    fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("a cellar", |_: &Params| {
            let mut b = NetBuilder::new();
            let keg = b.quantitative_place::<f64>("Keg");
            b.seed_amount(keg, 1.5);
            b.capacity(keg, 2.0);
            b.minimum(keg, 0.5);
            b.absolute_tolerance(keg, 0.1);
            b.port(keg);
            let orders = b.place::<String>("Orders");
            b.serializable(orders);
            b.seed(orders, ["ale".to_owned()]);
            let till = b.quantitative_place::<i64>("Till");
            b.seed_amount(till, 20);
            b.capacity(till, 30);
            b.minimum(till, 5);
            b.build()
        });
        let cellars = templates.clone();
        templates.register("a tavern", move |params: &Params| {
            let mut b = NetBuilder::new();
            let guests = b.place::<String>("Guests");
            b.serializable(guests);
            b.seed(guests, ["Ann".to_owned()]);
            b.subnet_place("Cellar", cellars.build("a cellar", params)?);
            b.quantitative_place::<i64>("Takings");
            b.transition(
                "Greet",
                (TakeArc::new(guests).named("guest"),),
                (guests.named("same"),),
                |guest: Lent<String>| (guest.clone(),),
            )
            .waits_for_launch();
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(b.build()?)
        });
        templates
    }

    fn of(template: &str) -> Net {
        let built = templates().build(template, &Params::new());
        built.expect("a net")
    }

    /// Loads the saved form `form` into `net`, or tells every reason.
    fn load(net: &mut Net, form: &Value) -> Result<(), CommandError> {
        let form = form.as_object().expect("a form");
        let decoded = net
            .judge_load(&Form::of_saved(form))
            .map_err(CommandError::first_of_a_load)?;
        net.load(decoded, |_| {});
        Ok(())
    }

    /// Loads a marking alone.
    fn import(net: &mut Net, marking: Value) -> Result<(), CommandError> {
        net.import_marking(&serde_json::from_value(marking).expect("a marking"))
    }

    /// The saved form of `net` with `entries` in its marking, `None` for one
    /// left out.
    fn with_marking(net: &Net, entries: &[(&str, Option<Value>)]) -> Value {
        let mut form = net.saved_value().expect("a form");
        let marking = form["marking"].as_object_mut().expect("a marking");
        for (name, entry) in entries {
            match entry {
                Some(entry) => marking.insert((*name).to_owned(), entry.clone()),
                None => marking.remove(*name),
            };
        }
        form
    }

    /// The words of a refusal, which leaves the net as it was.
    #[track_caller]
    fn refused(
        net: &mut Net,
        load: impl FnOnce(&mut Net) -> Result<(), CommandError>,
    ) -> CommandError {
        let before = net.saved_value().expect("a form");
        let refused = load(net).expect_err("refused");
        assert_eq!(net.saved_value().expect("a form"), before);
        refused
    }

    /// One place of a real number, with no capacity and no least.
    fn lake() -> Net {
        let mut b = NetBuilder::new();
        let lake = b.quantitative_place::<f64>("Lake");
        b.minimum(lake, f64::MIN);
        b.build().expect("a lake")
    }

    fn levels(net: &Net) -> Vec<AnyLevel> {
        let inner = net.subnet(PlaceId(1)).expect("the cellar");
        let of = |net: &Net| -> Vec<AnyLevel> {
            let places = net.places().filter_map(|(place, _)| net.any_level(place));
            places.collect()
        };
        [of(inner), of(net)].concat()
    }

    #[test]
    fn a_saved_form_loaded_gives_the_same_net() {
        let mut net = of("a tavern");
        let inner = with_marking(
            net.subnet(PlaceId(1)).expect("the cellar"),
            &[
                ("Keg", Some(json!(0.1 + 0.2 + 0.5))),
                ("Orders", Some(json!(["ale", "stout"]))),
                ("Till", Some(json!(3))),
            ],
        );
        let takings = json!((1_i64 << 60) + 1);
        let form = with_marking(
            &net,
            &[("Cellar", Some(json!([inner]))), ("Takings", Some(takings))],
        );
        net.record_events(true);
        load(&mut net, &form).expect("loaded");
        assert_eq!(net.saved_value().expect("a form"), form);
        let AnyLevel::Whole(till) = levels(&net)[1] else {
            panic!("a whole place")
        };
        assert_eq!((till.amount, till.minimum), (3, 5), "below its minimum");
        let told: Vec<_> = net.drain_events().collect();
        assert!(matches!(
            told[..],
            [crate::Event::Subnet { .. }, crate::Event::Resynced]
        ));

        let mut other = of("a tavern");
        load(&mut other, &form).expect("loaded");
        assert_eq!(levels(&other), levels(&net));
    }

    #[test]
    fn a_number_is_loaded_as_it_is_given() {
        let mut net = of("a cellar");
        for (given, kept) in [
            (json!(2), 2.0_f64),
            (json!(-0.0), 0.0),
            // Within the tolerance of a limit, and not moved to it.
            (json!(1.95), 1.95),
            (json!(0.55), 0.55),
            (json!(0.1 + 0.2), 0.1 + 0.2),
        ] {
            import(&mut net, json!({"Keg": given, "Till": 30})).expect("loaded");
            let Some(AnyLevel::Real(keg)) = net.any_level(PlaceId(0)) else {
                panic!("a real place")
            };
            assert_eq!(keg.amount.to_bits(), kept.to_bits());
        }
        assert_eq!(
            net.count(PlaceId(1)),
            0,
            "a place of tokens left out is emptied"
        );
    }

    #[test]
    fn a_form_that_leaves_numbers_out_is_refused_naming_each() {
        let mut net = of("a tavern");
        let cellar = net.subnet(PlaceId(1)).expect("the cellar");
        let inner = with_marking(cellar, &[("Keg", None), ("Till", None)]);
        let form = with_marking(
            &net,
            &[("Takings", None), ("Cellar", Some(json!([inner.clone()])))],
        );
        let words = "the saved net gives no number for quantitative place \"Takings\"; also, in \
                     subnet place \"Cellar\": the saved net gives no number for quantitative place \
                     \"Keg\", \"Till\"";
        let said = |refused: CommandError| refused.message_naming(None, None);
        assert_eq!(said(refused(&mut net, |net| load(net, &form))), words);
        let alone = json!({"Cellar": [inner]});
        assert_eq!(said(refused(&mut net, |net| import(net, alone))), words);
        let told = refused(&mut net, |net| load(net, &form));
        let CommandError::Net(NetError::IncompleteSave { part, missing, .. }) = told else {
            panic!("{told}")
        };
        assert_eq!((part, missing), ("numbers", vec!["Takings".to_owned()]));
    }

    /// A form without its `marking` leaves its numbers out too, as it is loaded
    /// and as a net is restored from it, and so does a subnet's entry. One that is
    /// no object is malformed, which is told alone.
    #[test]
    fn a_form_that_leaves_its_marking_out_names_the_numbers_too() {
        let mut net = of("a tavern");
        let without = |form: &Value| {
            let mut form = form.clone();
            form.as_object_mut().expect("a form").remove("marking");
            form
        };
        let (keys, takings) = (
            "the saved net leaves out \"marking\"",
            "the saved net gives no number for quantitative place \"Takings\"",
        );
        let form = without(&net.to_json().expect("a form"));
        let whole = [
            keys,
            "the saved net gives no entry for subnet place \"Cellar\"",
            takings,
        ];
        let said = refused(&mut net, |net| load(net, &form)).message_naming(None, None);
        assert_eq!(said, whole.join("; also, "));
        let restored = templates()
            .restore(form)
            .expect_err("it is refused")
            .to_string();
        assert!(restored.contains(takings), "{restored}");

        let cellar = net.subnet(PlaceId(1)).expect("the cellar");
        let inner = without(&cellar.to_json().expect("a form"));
        let form = with_marking(&net, &[("Cellar", Some(json!([inner])))]);
        let within = [
            keys,
            "the saved net gives no number for quantitative place \"Keg\", \"Till\"",
        ]
        .map(|why| format!("in subnet place \"Cellar\": {why}"));
        let said = refused(&mut net, |net| load(net, &form)).message_naming(None, None);
        assert_eq!(said, within.join("; also, "));

        let mut form = net.to_json().expect("a form");
        form["marking"] = json!([]);
        let said = refused(&mut net, |net| load(net, &form)).message_naming(None, None);
        assert!(!said.contains("gives no number"), "{said}");
    }

    #[test]
    fn a_marking_alone_gives_the_numbers_of_a_subnet_it_would_empty_too() {
        let mut net = of("a tavern");
        let told = refused(&mut net, |net| import(net, json!({"Takings": 1})));
        assert_eq!(
            told.message_naming(None, None),
            "in subnet place \"Cellar\": the saved net gives no number for quantitative place \
             \"Keg\", \"Till\""
        );
    }

    #[test]
    fn a_number_left_out_is_told_with_each_entry_of_the_other_kind() {
        let mut net = of("a cellar");
        let form = with_marking(
            &net,
            &[
                ("Keg", None),
                ("Orders", Some(json!(1.5))),
                ("Till", Some(json!([3]))),
                ("Vat", Some(json!(2))),
            ],
        );
        assert_eq!(
            refused(&mut net, |net| load(net, &form)).message_naming(None, None),
            "no place named \"Vat\"; also, the tokens of \"Orders\" must be a list, not a number; \
             also, the number of \"Till\" is an array, not a whole number; also, the saved net \
             gives no number for quantitative place \"Keg\""
        );
    }

    /// The entries of every net of the form, whichever leaves a number out.
    #[test]
    fn a_number_left_out_in_a_subnet_is_told_with_the_unfit_entries_of_every_net() {
        let mut net = of("a tavern");
        let cellar = net.subnet(PlaceId(1)).expect("the cellar");
        let inner = with_marking(cellar, &[("Keg", None), ("Till", Some(json!("none")))]);
        let form = with_marking(
            &net,
            &[
                ("Takings", Some(json!(1.5))),
                ("Cellar", Some(json!([inner]))),
            ],
        );
        assert_eq!(
            refused(&mut net, |net| load(net, &form)).message_naming(None, None),
            "the number of \"Takings\" is 1.5, a real number, not a whole number, which is an i64; \
             also, in subnet place \"Cellar\": the number of \"Till\" is a string, not a whole \
             number; also, in subnet place \"Cellar\": the saved net gives no number for \
             quantitative place \"Keg\""
        );
    }

    #[test]
    fn an_entry_that_is_no_number_of_the_place_is_malformed() {
        for (entry, words) in [
            (json!([20]), "is an array, not a whole number"),
            (json!(null), "is null, not a whole number"),
            (json!("20"), "is a string, not a whole number"),
            (json!(true), "is a boolean, not a whole number"),
            (json!({}), "is an object, not a whole number"),
            (
                json!(20.0),
                "is 20.0, a real number, not a whole number, which is an i64",
            ),
            (
                json!(1_u64 << 63),
                "is 9223372036854775808, past the range of a whole number, 64 bits signed",
            ),
        ] {
            let mut net = of("a cellar");
            let form = with_marking(&net, &[("Till", Some(entry))]);
            let told = refused(&mut net, |net| load(net, &form));
            let CommandError::Net(NetError::MalformedSave { what, why, also }) = told else {
                panic!("{told}")
            };
            assert_eq!(
                (&*what, why, also.len()),
                ("Till", format!("the number of \"Till\" {words}"), 0)
            );
        }
    }

    /// JSON has one kind of number: `2` and `2.0` are one, and digits that no
    /// `f64` holds are the `f64` nearest to them.
    #[test]
    fn a_whole_number_in_json_serves_for_the_real_nearest_to_it() {
        for (given, kept) in [
            (json!((1_i64 << 53) + 1), 9_007_199_254_740_992.0_f64),
            (json!(u64::MAX), 18_446_744_073_709_551_616.0),
            (json!(-3), -3.0),
        ] {
            let mut lake = lake();
            import(&mut lake, json!({"Lake": given})).expect("loaded");
            let Some(AnyLevel::Real(level)) = lake.any_level(PlaceId(0)) else {
                panic!("a real place")
            };
            assert_eq!(level.amount.to_bits(), kept.to_bits());
        }
    }

    #[test]
    fn a_marking_that_is_no_object_is_told_with_no_word_of_its_numbers() {
        for marking in [json!([1.5]), json!(null)] {
            let mut net = of("a cellar");
            let mut form = net.saved_value().expect("a form");
            form["marking"] = marking;
            let told = refused(&mut net, |net| load(net, &form));
            let CommandError::Net(NetError::MalformedSave { what, also, .. }) = told else {
                panic!("{told}")
            };
            assert_eq!((&*what, also.len()), ("marking", 0));
        }
    }

    #[test]
    fn every_malformed_number_is_told_beside_every_other_reason() {
        let mut net = of("a tavern");
        let greet = net.transition_named("Greet").expect("Greet");
        net.fire(greet).expect("enabled").expect("reserved");
        let cellar = net.subnet(PlaceId(1)).expect("the cellar");
        let inner = with_marking(
            cellar,
            &[
                ("Keg", Some(json!(2.05))),
                ("Orders", Some(json!(3))),
                ("Till", Some(json!("none"))),
            ],
        );
        let form = with_marking(
            &net,
            &[
                ("Takings", Some(json!(1.5))),
                ("Cellar", Some(json!([inner]))),
            ],
        );
        let told = refused(&mut net, |net| load(net, &form));
        let words = told.message_naming(None, None);
        let said: Vec<&str> = words.split("; also, ").collect();
        assert_eq!(said.len(), 5, "{words}");
        for (said, expected) in said.iter().zip([
            "in subnet place \"Cellar\": the tokens of \"Orders\" must be a list, not a number",
            "in subnet place \"Cellar\": the number of \"Till\" is a string, not a whole number",
            "the number of \"Takings\" is 1.5, a real number",
            // Compared exactly, though within the tolerance.
            "in subnet place \"Cellar\": place \"Keg\" has a capacity of 2.0, and 2.05 is above it",
            "firing 1 of transition \"Greet\" is reserved",
        ]) {
            assert!(said.starts_with(expected), "{said}");
        }
    }

    #[test]
    fn a_number_over_the_capacity_is_refused_and_one_at_it_loaded() {
        let mut net = of("a cellar");
        for (place, over, words) in [
            (
                "Keg",
                json!(2.0_f64.next_up()),
                "place \"Keg\" has a capacity of 2.0, and 2.0000000000000004 is above it",
            ),
            (
                "Till",
                json!(31),
                "place \"Till\" has a capacity of 30, and 31 is above it",
            ),
        ] {
            let form = with_marking(&net, &[(place, Some(over))]);
            let told = refused(&mut net, |net| load(net, &form));
            assert_eq!(told.message_naming(None, None), words);
            let CommandError::Net(NetError::AmountPastCapacity { held, present, .. }) = told else {
                panic!("{told}")
            };
            let zero = [AnyAmount::Whole(0), AnyAmount::Real(0.0)];
            let there = [AnyAmount::Whole(20), AnyAmount::Real(1.5)];
            assert!(zero.contains(&held) && there.contains(&present));
        }
        let form = with_marking(&net, &[("Keg", Some(json!(2))), ("Till", Some(json!(30)))]);
        load(&mut net, &form).expect("at each capacity");
    }
}
