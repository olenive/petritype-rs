//! A net's marking as JSON, out and back in: [`Marking`],
//! [`Net::export_marking`] and [`Net::import_marking`] (DESIGN §9, `serde`
//! feature).

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use serde::de::{Error as _, Unexpected};
use serde_json::Value;

use crate::error::{CommandError, NetError, PathStep};
use crate::event::Event;
use crate::ids::{FiringId, PlaceId, TokenId};
use crate::load::{DecodedForm, Form};
use crate::net::Net;
use crate::observe::resume;
use crate::one_call::into_subnet;
use crate::place::{ErasedToken, PlaceSlot, Taken};
use crate::template::in_a_save;

/// Every place's tokens as JSON, by place name, oldest first: what
/// [`Net::export_marking`] writes and [`Net::import_marking`] reads.
///
/// ```json
/// {"Door": ["Ada"], "Seats": ["Bram", "Cato"], "Standing": []}
/// ```
///
/// A [quantitative place](crate::NetBuilder::quantitative_place)'s entry is
/// its number, `"Water": 1.5`, and `get` and `iter` give no tokens for it.
///
/// Places are keyed by name, as on the rest of the JSON route, because a
/// name is what a saved file can know; they are kept in name order, so the
/// same marking always prints the same text. Each token is in the JSON form
/// of its place's type. Token ids are not part of it: a marking says *what*
/// is where, and an import gives every token a fresh id.
///
/// A [subnet place](crate::NetBuilder::subnet_place)'s entry is a list of
/// one: its subnet in the subnet's saved form (`Net`'s `Serialize`,
/// `{"template", "marking", "params", "built_with"?, "switched_on",
/// "autonomous", "counts", "highest_firing"}`), whose `marking` is this form
/// again. A port's tokens are written once, in its subnet's marking, so the
/// net around the subnet has no entry of its own for a port:
///
/// ```json
/// {"Door": ["Ada"],
///  "Level 3": [{"template": "Level",
///               "marking": {"Arena": [], "Exit Hall": [], "Lobby": ["Bram"]},
///               "params": {}, "switched_on": {"Walk": true}, "autonomous": {},
///               "counts": {}, "highest_firing": 0}]}
/// ```
///
/// It is plain data (`Clone`, `PartialEq`, `Serialize`, `Deserialize`,
/// transparent over the map), so two markings compare by place name, token
/// order and value, which is what a test of a save wants.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct Marking {
    /// Each a list or a number.
    places: BTreeMap<String, Value>,
}

impl<'de> serde::Deserialize<'de> for Marking {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Marking, D::Error> {
        let places = BTreeMap::<String, Value>::deserialize(deserializer)?;
        for (name, entry) in &places {
            let what = match entry {
                Value::Array(_) | Value::Number(_) => continue,
                Value::Null => Unexpected::Unit,
                Value::Bool(given) => Unexpected::Bool(*given),
                Value::String(given) => Unexpected::Str(given),
                Value::Object(_) => Unexpected::Map,
            };
            let expected = format!("a list of tokens or a number for place {name:?}");
            return Err(D::Error::invalid_type(what, &&*expected));
        }
        Ok(Marking { places })
    }
}

impl Marking {
    /// A marking with no places in it, which
    /// [`import_marking`](Net::import_marking) reads as "everything empty".
    pub fn new() -> Self {
        Marking::default()
    }

    /// The tokens of the place with this name, oldest first, or `None` if
    /// the marking does not mention the place or gives it a number.
    pub fn get(&self, place: &str) -> Option<&[serde_json::Value]> {
        self.entry(place)?.as_array().map(Vec::as_slice)
    }

    /// What the marking gives the place, a list of tokens or a number.
    pub(crate) fn entry(&self, place: &str) -> Option<&Value> {
        self.places.get(place)
    }

    /// Every place the marking mentions, in name order.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.places.keys().map(String::as_str)
    }

    /// Sets the number of one place.
    fn insert_number(&mut self, place: &str, number: serde_json::Number) {
        self.places.insert(place.to_owned(), number.into());
    }

    /// Sets the tokens of one place, oldest first, and returns what the
    /// marking held for it before, `None` for a number.
    pub fn insert(
        &mut self,
        place: impl Into<String>,
        tokens: Vec<serde_json::Value>,
    ) -> Option<Vec<serde_json::Value>> {
        match self.places.insert(place.into(), Value::Array(tokens)) {
            Some(Value::Array(before)) => Some(before),
            _ => None,
        }
    }

    /// Every place the marking gives tokens, or an empty list, in name order,
    /// with them.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[serde_json::Value])> {
        self.places
            .iter()
            .filter_map(|(name, entry)| Some((name.as_str(), entry.as_array()?.as_slice())))
    }

    /// How many places the marking mentions.
    pub fn len(&self) -> usize {
        self.places.len()
    }

    /// Whether the marking mentions no place at all.
    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }
}

impl Net {
    /// Every place's tokens as JSON, by place name, oldest first.
    ///
    /// What a save writes and [`import_marking`](Net::import_marking) reads
    /// back, into this net or into a fresh build of the same one. Every
    /// place must be marked [`serializable`](crate::NetBuilder::serializable),
    /// a [nested](crate::NetBuilder::place_nested) one included, whose
    /// tokens then carry their inner nets in the form `Net`'s `Serialize`
    /// gives them: so the marking of an outer net reaches all the way down.
    /// Empty places are listed too, as `[]`. A
    /// [quantitative place](crate::NetBuilder::quantitative_place) is written
    /// as its number.
    ///
    /// ```
    /// use petritype::NetBuilder;
    /// use petritype::serde_json::{self, json};
    ///
    /// let mut b = NetBuilder::new();
    /// let seats = b.place::<String>("Seats");
    /// let door = b.place::<String>("Door");
    /// b.serializable(seats);
    /// b.serializable(door);
    /// b.seed(seats, ["Bram".to_owned(), "Cato".to_owned()]);
    /// let net = b.build()?;
    ///
    /// let marking = net.export_marking()?;
    /// assert_eq!(
    ///     serde_json::to_value(&marking)?,
    ///     json!({"Door": [], "Seats": ["Bram", "Cato"]}),
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// Reading is not a change: nothing is emitted and no counter moves.
    /// A marking holds only landed work: a token a firing
    /// [in flight](Net::in_flight) took is written in its place, where it
    /// was, as if the firing had not been launched, which is what a failure
    /// of that firing would leave. A token that carries nets is written so
    /// too, its nets as they were: what its transition function writes into
    /// them lands with the firing. A number is written with what such firings
    /// took of it.
    ///
    /// A [subnet place](crate::NetBuilder::subnet_place) is written as a
    /// list of one, its subnet in its saved form (see [`Marking`]), so the
    /// marking reaches into subnets too, and a port's tokens are written
    /// there, once. A subnet built without a template has no saved form, and
    /// nor then has the net around it.
    ///
    /// # Errors
    ///
    /// Every reason that holds is told, in the order of the places and, in
    /// each, of its tokens, the first leading and the others its `also`:
    /// [`NetError::NotSerializable`] for a place that was not marked;
    /// [`NetError::CannotSerialize`] for each token whose own `Serialize`
    /// refused, such as one holding a net that no template built; and
    /// [`NetError::CannotSaveSubnet`] for a subnet place whose subnet no
    /// template built, or whose own save refused, carrying why with every
    /// reason of the subnet's.
    pub fn export_marking(&self) -> Result<Marking, NetError> {
        let mut marking = Marking::new();
        let mut refused = Vec::new();
        for (index, slot) in self.places.iter().enumerate() {
            // A port's tokens are written once, in its subnet's marking.
            if slot.meta.window.is_some() {
                continue;
            }
            let (place, name) = (PlaceId(index as u32), &slot.meta.name);
            if let Some(subnet) = &slot.subnet {
                match subnet.net().saved_value() {
                    Ok(saved) => {
                        marking.insert(name.clone(), vec![saved]);
                    }
                    Err(source) => refused.push(NetError::CannotSaveSubnet {
                        place,
                        name: name.clone(),
                        source,
                        also: Box::default(),
                    }),
                }
                continue;
            }
            if let Some(quantity) = slot.quantity.as_deref() {
                let number = quantity.saved().json().expect("a place's number is finite");
                marking.insert_number(name, number);
                continue;
            }
            let Some(to_json) = slot.meta.to_saved_json else {
                refused.push(NetError::NotSerializable {
                    place,
                    name: name.clone(),
                    also: Box::default(),
                });
                continue;
            };
            let mut tokens = Vec::new();
            for (token, value) in landed(slot) {
                match in_a_save(|| to_json(&**value)) {
                    Ok(json) => tokens.push(json),
                    Err(source) => refused.push(NetError::CannotSerialize {
                        place,
                        name: name.clone(),
                        token,
                        source,
                        also: Box::default(),
                    }),
                }
            }
            marking.insert(name.clone(), tokens);
        }
        NetError::first_of(refused)?;
        Ok(marking)
    }

    /// Replaces the whole marking with `marking`: every place emptied, then
    /// filled with the marking's tokens for it, oldest first.
    ///
    /// The inverse of [`export_marking`](Net::export_marking). A place the
    /// marking does not mention loads empty. Every token gets a **fresh
    /// id**: ids are not part of a marking, and this net's next ids are the
    /// ones it hands out. (A variant that keeps ids could follow.) Switches,
    /// parameters, whether each place's nets are autonomous, the in-flight set
    /// and the counters other than
    /// [`state_counter`](Net::state_counter) are left as they are.
    ///
    /// It notices nothing of the net's firings: one whose time is up is in
    /// flight until a call that launches, lands, waits or cancels
    /// ([`catch_up`](Net::catch_up)), and refuses the import meanwhile.
    ///
    /// A token of a [nested](crate::NetBuilder::place_nested) place is
    /// decoded with this net's [`templates`](Net::templates) in
    /// [scope](crate::Templates::scope), so its inner nets are rebuilt from
    /// the templates that built them; what they logged while being rebuilt
    /// is setup, and dropped, as for a seed.
    ///
    /// A [subnet place](crate::NetBuilder::subnet_place)'s entry, a list of one
    /// subnet in its saved form, goes into the subnet this net already holds,
    /// which keeps its id: the saved subnet must have been saved from the
    /// template that built this one, and from a net built with what this one
    /// was ([`param_built_with`](Net::param_built_with)), as its `built_with`
    /// says or, without one, its `params`, and its marking is imported into it
    /// by these same rules, its saved parameters set, its nets made
    /// autonomous or driven as saved, its
    /// saved switches thrown and its saved counts given back, each transition's
    /// launched the sum of its landed and failed and every count it does not
    /// save at zero; its next firing is numbered the larger of its own next
    /// number and one more than the save's `highest_firing`
    /// ([`FiringId`](crate::FiringId)), and its round robin and its
    /// turns start afresh. A subnet place the marking does
    /// not mention has its subnet's marking loaded empty, its parameters,
    /// switches, driven places and counts, its next number, its round robin
    /// and its turns, as they were.
    /// A port's tokens come in with its subnet's marking.
    ///
    /// # Events
    ///
    /// An import is a replacement, not a sequence of changes: it emits one
    /// [`Event::Resynced`] and no [`Removed`](Event::Removed) or
    /// [`Added`](Event::Added), and `state_counter` moves by one. A view
    /// that sees it re-reads the marking. Each subnet logs its own
    /// `Resynced`, for all its form sets, which comes
    /// out here first, lifted as an [`Event::Subnet`].
    ///
    /// Everything is set, here and in every net inside, before anyone is
    /// told: an observer reads the whole loaded net it is handed, and one
    /// that [stops on failure](crate::Observing::stop_on_failure) leaves the
    /// load whole, its panic going on once every observer is told. The
    /// tokens and parameters replaced are dropped after that.
    ///
    /// ```
    /// use petritype::{Event, Marking, NetBuilder};
    /// use petritype::serde_json::{self, json};
    ///
    /// let mut b = NetBuilder::new();
    /// let seats = b.place::<String>("Seats");
    /// b.serializable(seats);
    /// b.seed(seats, ["Ada".to_owned()]);
    /// let mut net = b.build()?;
    /// net.record_events(true);
    ///
    /// let marking: Marking = serde_json::from_value(json!({"Seats": ["Bram", "Cato"]}))?;
    /// net.import_marking(&marking)?;
    /// assert_eq!(net.count(seats.id()), 2);
    /// assert_eq!(net.drain_events().collect::<Vec<_>>(), [Event::Resynced]);
    /// assert_eq!(net.state_counter(), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// A rejected import leaves the net untouched and silent, subnets
    /// included. What is not there is told first and alone, all at once, the
    /// first leading and the others its `also`: each subnet's form saved from
    /// another template than built it
    /// ([`NetError::SavedFromAnotherTemplate`]), or from a net built with other values
    /// of its parameters ([`NetError::BuiltOtherwise`]), of which only the
    /// keys, and the names in its `built_with`, are looked at; then
    /// [`NetError::UnknownPlace`] for each place the marking names and this
    /// net does not have, and every name that a subnet's saved form gives of
    /// what its net lacks, each key that no saved form has among them
    /// ([`NetError::MalformedSave`]); then what each form leaves out that a
    /// saved form gives ([`NetError::IncompleteSave`]). Then, alone too,
    /// [`CommandError::NotSerializable`] for the first place, in id order,
    /// that was not marked serializable, this net's before its subnets',
    /// whether or not the marking mentions it: it could not be filled, and
    /// emptying it would lose what it holds.
    ///
    /// Any other refusal tells every reason that holds, in the order of
    /// [a refused write's](crate::NetError#the-reasons-of-a-refused-write),
    /// the first leading and the others its `also`:
    ///
    /// 1. what is given: each token that does not decode as its place's type
    ///    ([`NetError::InvalidToken`]) and each part of a saved form that
    ///    is not of its shape ([`NetError::MalformedSave`]); then each key
    ///    that cannot be read; then what the nets the tokens carry are
    ///    refused for; then a subnet's parameters, and its switches,
    ///    which of its places are autonomous, and counts;
    /// 2. the net's definition: a subnet place whose subnet no template
    ///    built, whether or not the marking mentions it
    ///    ([`NetError::SubnetNotSaved`]); then each encapsulated net around,
    ///    the nearest first, while a scope lends this net from inside them
    ///    ([`NetError::EncapsulatedNet`] with no place);
    /// 3. [`NetError::PlaceFull`] for more tokens than a place's
    ///    [capacity](crate::NetBuilder::capacity), counted over the tokens
    ///    given alone (a place below its
    ///    [minimum](crate::NetBuilder::minimum) is restored as saved);
    /// 4. [`NetError::InFlight`] for each firing
    ///    [in flight](Net::in_flight), [reserved](Net::firings_reserved) or
    ///    between tries in this net or in any net inside it, at any depth: it
    ///    would land, or launch, into the marking imported, or into a net the
    ///    import throws away. This net's own come first, then its subnets',
    ///    level by level, each with those of the nets its tokens carry; its
    ///    `path` names the way down.
    ///
    /// Within a kind the places go in the order declared, a subnet's in its
    /// place's turn, and a subnet's reason is told as a
    /// [`NetError::CannotLoadSubnet`], naming its place, at each depth.
    ///
    /// Land a firing first ([`wait`](Net::wait)), or cancel it
    /// ([`cancel_in_flight`](Net::cancel_in_flight)), which a reservation
    /// needs. A cancel leaves standing what is reserved or in flight in a net
    /// whose token an abandoned function that has not returned keeps, so such
    /// an import waits until that function has returned and a cancel has
    /// ended it. A firing of the net around a subnet, on one of the subnet's
    /// ports, keeps the subnet out of reach until it lands
    /// ([`subnet_scope`](Net::subnet_scope) refuses it), so no import into a
    /// subnet meets one.
    ///
    /// ```
    /// use petritype::{CommandError, Lent, Marking, NetBuilder, NetError, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let done = b.place::<u32>("Done");
    /// b.serializable(inbox);
    /// b.serializable(done);
    /// b.seed(inbox, [1]);
    /// let work = b.transition("Work", (TakeArc::new(inbox).named("inbox"),), (done.named("done").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),)).id();
    /// let mut net = b.build()?;
    ///
    /// let firing = net.fire(work)?.expect("named");
    /// let refused = net.import_marking(&Marking::new());
    /// assert!(matches!(
    ///     refused,
    ///     Err(CommandError::Net(NetError::InFlight { transition, .. })) if transition == work
    /// ));
    /// assert!(net.wait(&[firing])?[0].landed());
    /// net.import_marking(&Marking::new())?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn import_marking(&mut self, marking: &Marking) -> Result<(), CommandError> {
        let decoded = self
            .judge_load(&Form::of_marking(marking))
            .map_err(CommandError::first_of_a_load)?;
        self.load(decoded, |_| {});
        Ok(())
    }

    /// Loads a whole saved form, what [`to_json`](Net::to_json) gives, into
    /// this net: its marking, as [`import_marking`](Net::import_marking)
    /// does, and beside it the value of every parameter, the switch of every
    /// transition, whether the nets of each place are autonomous, and every
    /// count, in this net and in
    /// every subnet.
    ///
    /// So a net that no template built is brought back: build it again by
    /// the same code and load its save into it.
    /// [`Templates::restore`](crate::Templates::restore) builds the net of a
    /// form that names a template.
    ///
    /// The net keeps its id, its observers and what it was built with
    /// ([`param_built_with`](Net::param_built_with)); its round robin and
    /// its turns start afresh. Each transition's launched is the sum of its
    /// landed and failed, one the form does not count at zero, and the next
    /// firing is numbered the larger of the net's own next number and one
    /// more than the form's `highest_firing`, and so in each subnet by its
    /// own ([`FiringId`](crate::FiringId)); a form that does not give it is
    /// loaded as if it gave the landed and failed firings it counts. A transition
    /// enabled before the load and after it keeps its wait. It is one
    /// change, told as an import is, by one [`Event::Resynced`] of each net,
    /// a subnet's first, once everything is set.
    ///
    /// The template a form names must be the one that built the net, where
    /// each has one: a form that names none, or `null`, loads into a net of
    /// a template, and one that names one loads into a net that no template
    /// built. A net of a template must also have been built with what the
    /// form's `built_with` says, or, without one, its `params`; one that no
    /// template built, with what `built_with` says where the form gives it.
    ///
    /// ```
    /// use petritype::{Net, NetBuilder};
    /// use petritype::serde_json::json;
    ///
    /// fn desk() -> Result<Net, petritype::BuildError> {
    ///     let mut b = NetBuilder::new();
    ///     let seats = b.place::<String>("Seats");
    ///     b.serializable(seats);
    ///     b.port(seats);
    ///     b.param("open", true);
    ///     b.build()
    /// }
    ///
    /// let mut net = desk()?;
    /// let seats = net.place_ref::<String>("Seats").expect("declared");
    /// net.put(seats, "Ada".to_owned());
    /// net.set_param("open", false)?;
    /// let saved = net.to_json()?;
    /// assert_eq!(saved["marking"], json!({"Seats": ["Ada"]}));
    ///
    /// let mut again = desk()?;
    /// again.load_saved(&saved)?;
    /// assert_eq!(again.to_json()?, saved);
    /// assert_eq!(again.param::<bool>("open"), Some(&false));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// A refused load leaves the net untouched and silent, and tells every
    /// reason in the order of a refused
    /// [`import_marking`](Net::import_marking): the form is judged as a
    /// subnet's entry there is, but that it need not name a template.
    /// [`NetError::SavedFromAnotherTemplate`], [`NetError::BuiltOtherwise`]
    /// and the names that are not there or left out are told alone, all of
    /// them at once. What is no object is a [`NetError::MalformedSave`].
    pub fn load_saved(&mut self, saved: &Value) -> Result<(), CommandError> {
        let decoded = self
            .judge_saved(saved)
            .map_err(CommandError::first_of_a_load)?;
        self.load(decoded, |_| {});
        Ok(())
    }

    // ----- internals ------------------------------------------------------

    /// Carries out a load [judged](Net::judge_load): everything it gives is
    /// set, in this net and in every net inside it, and only then is anyone
    /// told. What of a designer's runs comes once the load is whole, in this
    /// order:
    ///
    /// 1. the listing of the nets each token loaded carries, which go by
    ///    this net's clock from here;
    /// 2. what the timed transitions ask to be noted, their guards and
    ///    timings, the innermost nets first;
    /// 3. the observers, told [`Event::Resynced`] of each net, a subnet's
    ///    in its place's turn and before this net's;
    /// 4. the `Drop` of the tokens and the parameters' values replaced.
    ///
    /// The first panic of an observer that stops on failure, or else of a
    /// `Drop`, goes on after all of it.
    ///
    /// `settle` is what the caller changes besides, before anyone is told:
    /// of a net built for this load, what a new net starts with.
    pub(crate) fn load(&mut self, decoded: DecodedForm, settle: impl FnOnce(&mut Net)) {
        let mut replaced = Vec::new();
        self.set_form(decoded, &mut replaced);
        settle(self);
        self.share_clock_in_subnets();
        self.note_loaded();
        let ((), mut first) = self.keeping_panics(Net::tell_loaded);
        // One by one, so that one that fails keeps no other from its turn.
        for each in replaced {
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| drop(each))) {
                first.get_or_insert(panic);
            }
        }
        resume(first);
    }

    /// Sets all that `decoded` gives, here and in every subnet, telling
    /// nobody, and counts it as one change of each net: the marking, and,
    /// where they are given, the parameters, the switches, which places
    /// are autonomous, and the counts. What was there is added to `replaced`. Nothing of a
    /// designer's runs.
    fn set_form(&mut self, decoded: DecodedForm, replaced: &mut Vec<ErasedToken>) {
        // Every place is refilled, so the key index is rebuilt from nothing
        // as the tokens go in (DESIGN §8.3); a port's tokens are its
        // subnet's to index.
        self.index.clear();
        for (index, tokens) in decoded.marking.tokens.into_iter().enumerate() {
            let slot = &mut self.places[index];
            if slot.meta.window.is_some() || slot.meta.subnet {
                continue;
            }
            replaced.extend(slot.tokens.take_all());
            for (token, keys) in tokens {
                self.insert_read(PlaceId(index as u32), token, keys);
            }
        }
        for (index, number) in decoded.marking.numbers {
            let quantity = self.places[index].quantity.as_deref_mut();
            quantity.expect("a quantitative place").load(number);
        }
        for (index, decoded) in decoded.marking.subnets {
            let place = PlaceId(index as u32);
            let subnet = self.loaded_subnet(index);
            subnet.set_form(decoded, replaced);
            let level = into_subnet(place, subnet.id());
            let mut lifted = subnet.take_lifted();
            self.lift_ports(place);
            self.count_lifted(&mut lifted, &level);
        }
        for (param, value) in decoded.params {
            replaced.push(self.params[param].replace(value));
            // What a timing makes of it is worked out again.
            self.kept.mark_param(param);
        }
        self.settle_limits();
        for (transition, switched_on) in decoded.switched_on {
            self.transitions[transition.0 as usize].switched_on = switched_on;
        }
        for (place, autonomous) in decoded.autonomous {
            self.places[place].set_autonomous(autonomous);
        }
        if let Some(fired) = decoded.fired {
            for (slot, counts) in self.transitions.iter_mut().zip(fired.counts) {
                slot.counts = counts;
            }
            // A net that lives gives no number again, and one built for this
            // load has given none.
            let after = FiringId::new(fired.highest.saturating_add(1));
            if after.0 > self.next_firing.0 {
                self.next_firing = after;
            }
            // A saved form keeps neither.
            self.last_pick = None;
            self.last_turn = None;
        }
        // Everything was replaced: every answer is worked out again.
        self.mark_all();
        self.count_change();
    }

    /// Has the nets the tokens of this net and of each subnet carry go by
    /// its clock.
    pub(crate) fn share_clock_in_subnets(&self) {
        for slot in &self.places {
            if let Some(subnet) = slot.subnet.as_deref() {
                subnet.net().share_clock_in_subnets();
            }
        }
        self.share_clock_within();
    }

    /// Notes the timed transitions a load reached, each subnet's before
    /// this net's.
    fn note_loaded(&self) {
        for slot in &self.places {
            if let Some(subnet) = slot.subnet.as_deref() {
                subnet.net().note_loaded();
            }
        }
        self.note_changes();
    }

    /// Tells [`Event::Resynced`] of each subnet, in place order, each after
    /// those inside it, and then of this net: a load that is whole, whose
    /// changes were counted as they were made.
    fn tell_loaded(&mut self) {
        for index in 0..self.places.len() {
            if self.places[index].subnet.is_none() {
                continue;
            }
            let place = PlaceId(index as u32);
            let lent = self.observation.lend(|| PathStep::Subnet { place });
            let subnet = self.loaded_subnet(index);
            subnet.set_lent(lent);
            let ((), panicked) = subnet.keeping_panics(Net::tell_loaded);
            subnet.set_lent(None);
            let level = into_subnet(place, subnet.id());
            let lifted = subnet.take_lifted();
            self.lift_in(lifted, &level);
            if let Some(panic) = panicked {
                self.observer_panicked(panic);
            }
        }
        if self.observed() {
            self.tell((Event::Resynced, None));
        }
    }

    /// The subnet of the subnet place at `index`.
    fn loaded_subnet(&mut self, index: usize) -> &mut Net {
        let subnet = self.places[index].subnet_net_mut();
        subnet.expect("a subnet place holds its subnet, which no firing reads as a load begins")
    }
}

/// A place's tokens as a save writes them, in order of arrival: those in
/// its queue, and those firings in flight took, where they were.
pub(crate) fn landed(slot: &PlaceSlot) -> impl Iterator<Item = (TokenId, &ErasedToken)> {
    // A place keeps what was taken in id order, to find it by id.
    let mut out: Vec<&Taken> = slot.taken.iter().collect();
    out.sort_unstable_by_key(|taken| taken.arrival);
    let mut queue = slot.tokens.iter().enumerate().peekable();
    let mut taken = out.into_iter().peekable();
    fn kept(out: &Taken) -> (TokenId, &ErasedToken) {
        (out.token, &out.value)
    }
    std::iter::from_fn(move || match (queue.peek(), taken.peek()) {
        (Some(&(at, _)), Some(out)) if out.arrival < slot.tokens.arrival_at(at) => {
            taken.next().map(kept)
        }
        (Some(_), _) => queue.next().map(|(_, (token, value))| (*token, value)),
        (None, Some(_)) => taken.next().map(kept),
        (None, None) => None,
    })
}
