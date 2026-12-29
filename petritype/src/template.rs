//! Templates (nets built by name) and the JSON form of a net they make
//! possible: [`Templates`], `Serialize` and `Deserialize` for [`Net`], and
//! [`Net::duplicate`] (DESIGN §6.6, `serde` feature).
//!
//! A `Net` cannot be written out whole: its transition functions, guards
//! and priorities are closures. What can be written is which function built
//! it and what has happened to it since (the marking, the parameters, the
//! switches), and that is enough to get it back, by calling the function
//! again and putting the rest in. A *template* is such a function
//! registered under a name, and a net built through one is *stamped* with
//! it, so the net knows how to be rebuilt without a registry in hand.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use serde::de::Error as _;
use serde::ser::Error as _;
use serde_json::{Map, Value};

use crate::error::{CommandError, NetError, TemplateError};
use crate::ids::FiringId;
use crate::load::{BUILT_WITH, Form};
use crate::marking::Marking;
use crate::nested::Stepping;
use crate::net::Net;
use crate::param::{ParamSlot, param_slot, param_slot_index};
use crate::place::ErasedToken;
use crate::said::{words_of_a_load, words_without_ids};
use crate::transition::Counts;

/// What a template's factory is given: parameters by name, as JSON.
///
/// The same type, under the same name, as `petritype_runner::Params`, the
/// load parameters of a net process, so a runner's factory and a template
/// line up.
pub type Params = serde_json::Map<String, serde_json::Value>;

/// A template's factory, stored: the shape of a runner's net factory, with
/// the error boxed.
pub(crate) type Factory = Arc<dyn Fn(&Params) -> Result<Net, BoxedError> + Send + Sync>;

/// An error of any kind that can cross a thread.
type BoxedError = Box<dyn Error + Send + Sync>;

/// A registry of templates: functions that build a [`Net`], each under a
/// name.
///
/// A template is how a net that lives inside a token is saved and restored,
/// and how it is copied: a [`Net`] cannot be cloned or written out whole,
/// because its transition functions are closures, but the function that
/// built it can be called again. A net built with
/// [`build`](Templates::build) is *stamped*: it remembers the template's
/// name, the [`Params`] it was given and the factory itself, so that
/// [`Net::duplicate`] and `Serialize` need no registry. Restoring does,
/// since a saved net is only text, and finds one through
/// [`scope`](Templates::scope).
///
/// ```
/// use petritype::{NetBuilder, Params, Templates};
///
/// let mut templates = Templates::new();
/// templates.register("Counter", |params: &Params| {
///     let start = params.get("start").and_then(|start| start.as_u64()).unwrap_or(0);
///     let mut b = NetBuilder::new();
///     let count = b.place::<u64>("Count");
///     b.serializable(count);
///     b.seed(count, [start]);
///     b.build()
/// });
///
/// let mut params = Params::new();
/// params.insert("start".into(), 7.into());
/// let net = templates.build("Counter", &params)?;
/// assert_eq!(net.template(), Some("Counter"));
///
/// // Saved as text and back, through the same registry.
/// let saved = net.to_json()?;
/// assert_eq!(saved["template"], "Counter");
/// let restored = templates.restore(saved)?;
/// assert_eq!(restored.export_marking()?, net.export_marking()?);
/// assert_ne!(restored.id(), net.id(), "a restored net is a new net");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// Cloning is cheap (the factories are shared), and a registry is `Send +
/// Sync`, so one can be handed to every net that needs it:
/// [`NetBuilder::templates`](crate::NetBuilder::templates) gives a net the
/// registry its nested tokens are restored from.
#[derive(Clone, Default)]
pub struct Templates {
    /// By name, so that [`names`](Templates::names) lists them in a stable
    /// order. Shared: a registry is cloned every time a scope opens.
    factories: Arc<BTreeMap<String, Factory>>,
}

impl Templates {
    /// A registry with no templates in it.
    pub fn new() -> Self {
        Templates::default()
    }

    /// Registers `factory` under `name`, replacing any template of that
    /// name. Chainable.
    ///
    /// A name has at least one character: [`build`](Templates::build)
    /// refuses the empty string, and so does
    /// [`NetBuilder::build`](crate::NetBuilder::build) for a net given a
    /// registry that holds it ([`BuildError::EmptyName`](crate::BuildError::EmptyName)).
    ///
    /// The factory is the shape of a runner's net factory: it takes
    /// [`Params`] and returns a built net or an error, which may be any
    /// error that converts into a boxed one: a
    /// [`BuildError`](crate::BuildError) from
    /// [`NetBuilder::build`](crate::NetBuilder::build), a `String`, a type
    /// of the author's own.
    ///
    /// When a net is built again, from a save or as a duplicate, its factory
    /// is given the values the net's parameters had as it was built
    /// ([`Net::param_built_with`]), by name, and the present ones are then
    /// set over what it built. A factory therefore reads what it needs from
    /// its net's own parameters, with a default for each, and builds the net
    /// with the values it is handed: one that builds it with another value
    /// of a parameter is refused ([`NetError::BuiltOtherwise`]).
    pub fn register<F, E>(&mut self, name: impl Into<String>, factory: F) -> &mut Self
    where
        F: Fn(&Params) -> Result<Net, E> + Send + Sync + 'static,
        E: Into<BoxedError>,
    {
        let factory: Factory = Arc::new(move |params: &Params| factory(params).map_err(Into::into));
        Arc::make_mut(&mut self.factories).insert(name.into(), factory);
        self
    }

    /// The names of the registered templates, in name order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.factories.keys().map(String::as_str)
    }

    /// Builds a net from the template named `name`, handing its factory
    /// `params`, and stamps it with the template (see
    /// [`Net::template`]).
    ///
    /// # Errors
    ///
    /// [`TemplateError::EmptyName`] for the empty string, which names no
    /// template a net can be saved by, even one registered under it;
    /// [`TemplateError::NoSuchTemplate`] for a name this
    /// registry does not have; and [`TemplateError::Factory`] carrying
    /// whatever the factory returned.
    pub fn build(&self, name: &str, params: &Params) -> Result<Net, TemplateError> {
        if name.is_empty() {
            return Err(TemplateError::EmptyName);
        }
        let factory = self
            .factories
            .get(name)
            .ok_or_else(|| TemplateError::NoSuchTemplate {
                name: name.to_owned(),
            })?;
        build_stamped(name, factory, params).map_err(|source| TemplateError::Factory {
            name: name.to_owned(),
            source,
        })
    }

    /// Runs `f` with this registry in scope: a [`Net`] deserialised inside
    /// `f`, at any depth, is rebuilt from it.
    ///
    /// `Deserialize` for a type with a `Net` field cannot be handed a
    /// registry, so `Net`'s finds one here, in a stack kept per thread.
    /// Scopes nest, and a template is looked for innermost first, then
    /// outwards: a net restoring its own nested tokens opens a scope of its
    /// own registry inside whatever scope restored it. A net opens its scope
    /// itself wherever it decodes tokens
    /// ([`import_marking`](Net::import_marking),
    /// [`Command::from_json`](crate::Command::from_json),
    /// [`apply_json`](Net::apply_json)), so a caller that goes through the
    /// net never needs this; [`restore`](Templates::restore) is the one-call
    /// form for a net saved on its own.
    ///
    /// Deserialising a `Net` with no scope open is a serde error saying so.
    /// The scope closes when `f` returns or panics.
    pub fn scope<R>(&self, f: impl FnOnce() -> R) -> R {
        /// Closes the scope on the way out, by return or by unwinding.
        struct Close;
        impl Drop for Close {
            fn drop(&mut self) {
                SCOPE.with(|scope| {
                    scope.borrow_mut().pop();
                });
            }
        }
        SCOPE.with(|scope| scope.borrow_mut().push(self.clone()));
        let _close = Close;
        f()
    }

    /// A net from its saved JSON (`Net`'s `Serialize` form, `{"template",
    /// "marking", "params", "built_with"?, "switched_on", "stepping",
    /// "counts"}`), rebuilt from this registry: [`scope`](Templates::scope)
    /// around `serde_json::from_value`.
    ///
    /// The net is rebuilt by its template's factory, given what it was built
    /// with, the saved `built_with` or, without one, the saved parameters,
    /// and must have been built with exactly that;
    /// then its marking is imported, every saved parameter set,
    /// every saved switch thrown, every saved stepping rule set and every
    /// saved count given back, each
    /// transition's launched the sum of its landed and failed. A subnet the
    /// factory builds is filled from its entry in the marking, checked
    /// against the template that built it and what it was built with
    /// ([`Net::import_marking`]). Its
    /// log is empty and its change counters are at zero, as a freshly built
    /// net's are, and so are every subnet's: restoring is setup, and what
    /// the factory fired is not counted. Its tokens have fresh ids, and it
    /// is a new net, with a new [`NetId`](crate::NetId). Its next firing is
    /// numbered one more than the landed and failed firings the save counts,
    /// and so in each net inside it by its own ([`FiringId`]).
    ///
    /// Every number is loaded as `value` has it. `serde_json` reads about 8
    /// in 100 reals of a text a last digit off, unless its feature
    /// `float_roundtrip` is on, so a program that reads a saved text itself
    /// turns that on where the last digit matters to it.
    ///
    /// # Errors
    ///
    /// A serde error for a value that names no template, an unknown template
    /// or a factory that failed; and for a form the net does not take, which
    /// tells every reason, as a refused [`Net::import_marking`] does, in
    /// words alone.
    pub fn restore(&self, value: serde_json::Value) -> Result<Net, serde_json::Error> {
        self.scope(|| serde_json::from_value(value))
    }

    /// Adds every template of `other` to this registry, `other`'s winning a
    /// name both have.
    pub(crate) fn merge(&mut self, other: &Templates) {
        if self.factories.is_empty() {
            self.factories = Arc::clone(&other.factories);
            return;
        }
        let factories = Arc::make_mut(&mut self.factories);
        for (name, factory) in other.factories.iter() {
            factories.insert(name.clone(), Arc::clone(factory));
        }
    }
}

/// The names, in order: a factory is a closure and has nothing to print.
impl fmt::Debug for Templates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Templates")
            .field("names", &self.names().collect::<Vec<_>>())
            .finish()
    }
}

/// What a net built from a template remembers of it: enough to build the
/// net again with no registry in hand.
#[derive(Clone)]
pub(crate) struct Stamp {
    /// The template's name, which a save writes as `"template"`.
    pub(crate) name: String,
    /// What the factory was given.
    pub(crate) params: Params,
    /// The factory itself, shared with the registry it came from.
    pub(crate) factory: Factory,
}

impl fmt::Debug for Stamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stamp")
            .field("name", &self.name)
            .field("params", &self.params)
            .finish_non_exhaustive()
    }
}

/// Calls a factory and stamps what it built.
fn build_stamped(name: &str, factory: &Factory, params: &Params) -> Result<Net, BoxedError> {
    // A saved net names its template, and the empty string names none: a
    // net saved under it is not rebuilt, as `Templates::build` makes none.
    if name.is_empty() {
        return Err(Box::new(TemplateError::EmptyName));
    }
    let mut net = factory(params)?;
    net.stamp = Some(Stamp {
        name: name.to_owned(),
        params: params.clone(),
        factory: Arc::clone(factory),
    });
    Ok(net)
}

thread_local! {
    /// The registries in scope on this thread, outermost first: see
    /// [`Templates::scope`].
    static SCOPE: RefCell<Vec<Templates>> = const { RefCell::new(Vec::new()) };
}

/// The factory of the template named `name`, innermost scope first, or the
/// message of a serde error saying why there is none.
///
/// The borrow of the stack ends before the factory is returned: calling it
/// may open scopes of its own.
fn in_scope(name: &str) -> Result<Factory, String> {
    SCOPE.with(|scope| {
        let scope = scope.borrow();
        if scope.is_empty() {
            return Err(String::from(
                "no template registry in scope: deserialise inside Templates::scope",
            ));
        }
        scope
            .iter()
            .rev()
            .find_map(|templates| templates.factories.get(name).cloned())
            .ok_or_else(|| {
                let mut names: Vec<&str> = scope.iter().flat_map(Templates::names).collect();
                names.sort_unstable();
                names.dedup();
                format!("no template named {name:?} in scope (registered: {names:?})")
            })
    })
}

thread_local! {
    /// Whether this thread is writing a token of a net being saved
    /// ([`in_a_save`]).
    static IN_A_SAVE: Cell<bool> = const { Cell::new(false) };
}

/// Runs `write`, which writes one token of a net being saved: a net the
/// token carries is then refused where no template built it, since no
/// restore could build it again.
///
/// `Serialize` for a type with a `Net` field cannot be told what it is
/// asked for, so `Net`'s finds it here, as `Deserialize` finds its registry
/// in [scope](Templates::scope).
pub(crate) fn in_a_save<R>(write: impl FnOnce() -> R) -> R {
    /// Puts back what was, by return or by unwinding.
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            IN_A_SAVE.set(self.0);
        }
    }
    let _before = Before(IN_A_SAVE.replace(true));
    write()
}

thread_local! {
    /// What came of the nets of the token this thread asks something of beside
    /// them ([`nets_aside`]); `None` where it asks nothing so.
    static ASIDE: Cell<Option<NetsRead>> = const { Cell::new(None) };
}

/// The nets read as a token is read with them [aside](nets_aside).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NetsRead {
    /// How many there were.
    pub(crate) nets: usize,
    /// How many texts of a real that is no number their forms held, whatever
    /// each was meant as ([`texts_in`](crate::json_form::texts_in)).
    pub(crate) texts: usize,
}

/// Runs `ask`, which writes or reads a token to ask something of what it is
/// beside its nets: each net is written as nothing and read as a net with no
/// nodes, so no template is called. With what was read of them.
pub(crate) fn nets_aside<R>(ask: impl FnOnce() -> R) -> (R, NetsRead) {
    /// Puts back what was, by return or by unwinding.
    struct Before(Option<NetsRead>);
    impl Drop for Before {
        fn drop(&mut self) {
            ASIDE.set(self.0);
        }
    }
    let _before = Before(ASIDE.replace(Some(NetsRead::default())));
    let answer = ask();
    (answer, ASIDE.get().unwrap_or_default())
}

/// What was read so far of the nets that are [aside](nets_aside), `None` where
/// none are.
pub(crate) fn nets_read_aside() -> Option<NetsRead> {
    ASIDE.get()
}

/// A net as it is written: the template that builds it, if one did, and
/// what has happened to it since (DESIGN §6.6).
#[derive(serde::Serialize)]
struct Saved<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    template: Option<&'a str>,
    marking: Marking,
    params: Params,
    /// Where a template built the net and a parameter is another than it was
    /// built with.
    #[serde(skip_serializing_if = "Option::is_none")]
    built_with: Option<Params>,
    switched_on: BTreeMap<&'a str, bool>,
    /// Of each place that holds nets, in the order declared.
    #[serde(serialize_with = "in_order")]
    stepping: Vec<(&'a str, Stepping)>,
    counts: BTreeMap<&'a str, SavedCounts>,
}

/// Writes `entries` as an object, in the order they are in.
fn in_order<S: serde::Serializer>(
    entries: &[(&str, Stepping)],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(entries.iter().copied())
}

/// A transition's landed and failed firings as a save writes them: what a
/// save holds of its [`Counts`](crate::Counts), since a save holds only
/// landed work.
#[derive(serde::Serialize)]
struct SavedCounts {
    landed: u64,
    failed: u64,
}

impl Net {
    /// The name of the template this net was built from, or `None` for a
    /// net built some other way.
    ///
    /// Set by [`Templates::build`] and by restoring a saved net. A stamped
    /// net can be [duplicated](Net::duplicate), and its save restored; an
    /// unstamped one can be saved, and its save loaded into a net built by
    /// the same code ([`load_saved`](Net::load_saved)), but nothing else
    /// knows how to build it again. So a net that a token carries or a
    /// [subnet](crate::NetBuilder::subnet_place) holds is saved only if it is
    /// stamped, and the net around it can then be: build it through a
    /// template, as the outer net's own factory does when it is a template
    /// too.
    pub fn template(&self) -> Option<&str> {
        self.stamp.as_ref().map(|stamp| stamp.name.as_str())
    }

    /// The value the parameter `name` had as this net was built, or `None`
    /// for a net no template built and where [`param`](Net::param) gives
    /// none: a name the net has no parameter by, or one of another type than
    /// `T`.
    ///
    /// A net built from a template keeps what it was built with, whatever
    /// its parameters are [set](Net::set_param) to later, since its places
    /// and transitions may follow a parameter. Whatever builds the net again,
    /// a [duplicate](Net::duplicate) or a [restore](Templates::restore),
    /// hands the template these values and then sets the present ones, so
    /// that the net comes back with its shape and its values.
    ///
    /// ```
    /// use petritype::{NetBuilder, Params, Templates};
    ///
    /// let mut templates = Templates::new();
    /// templates.register("Rack", |params: &Params| {
    ///     let pumps = params.get("pumps").and_then(|pumps| pumps.as_u64()).unwrap_or(2);
    ///     let mut b = NetBuilder::new();
    ///     b.param("pumps", pumps);
    ///     for number in 1..=pumps {
    ///         let water = b.place::<f64>(format!("Pump {number}"));
    ///         b.serializable(water);
    ///     }
    ///     b.build()
    /// });
    /// let mut rack = templates.build("Rack", &Params::new())?;
    /// rack.set_param("pumps", 3_u64)?;
    ///
    /// let copy = rack.duplicate()?;
    /// assert_eq!(copy.places().count(), 2, "the shape it had");
    /// assert_eq!(copy.param::<u64>("pumps"), Some(&3));
    /// assert_eq!(copy.param_built_with::<u64>("pumps"), Some(&2));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn param_built_with<T: 'static>(&self, name: &str) -> Option<&T> {
        self.stamp.as_ref()?;
        let slot = param_slot(&self.params, name)?;
        slot.built_with.downcast_ref::<T>()
    }

    /// The registry this net decodes its nested tokens with, as given to
    /// [`NetBuilder::template`](crate::NetBuilder::template) and
    /// [`NetBuilder::templates`](crate::NetBuilder::templates); empty if
    /// none was.
    pub fn templates(&self) -> &Templates {
        &self.templates
    }

    /// This net in its saved form, as a JSON value: `Serialize`, for a
    /// caller that wants the value rather than text. It is brought back by
    /// [`Templates::restore`], where a template built the net, or by
    /// [`load_saved`](Net::load_saved).
    ///
    /// # Errors
    ///
    /// Whatever `Serialize` refuses: see the impl.
    pub fn to_json(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::to_value(self)
    }

    /// A copy of this net: built again by the template that built it, then
    /// given this net's marking, parameters, switches and counts.
    ///
    /// A `Net` cannot be cloned (its transition functions are closures, and
    /// an airborne transition function is not even in it), but the factory
    /// that built it can be called again, and the rest is data. The factory
    /// is given the [`Params`] it was given first, with the value every
    /// parameter had as this net was built over them
    /// ([`param_built_with`](Net::param_built_with)), so that the copy has
    /// this net's shape. Then the marking goes across as
    /// [`export_marking`](Net::export_marking) writes it, every parameter
    /// value is cloned across, and every switch, each
    /// transition's landed and failed [counts](Net::counts), its launched
    /// their sum as for a save, the [label limit](Net::label_limit) and
    /// every nested place's [stepping rule](Net::set_stepping) are copied.
    /// The [tie-break](Net::tie_break) and the
    /// [selector](crate::NetBuilder::selector) are the definition's, which
    /// the factory gives the copy; neither cursor is copied (the round
    /// robin's and the ring's): a copy starts its rounds afresh.
    ///
    /// Every place must be serializable, since the marking crosses as JSON;
    /// so the tokens of this net's own nested places are rebuilt from their
    /// saved form, their inner nets by the templates of the copy's
    /// [`templates`](Net::templates) or of any registry in
    /// [scope](Templates::scope), as an import would.
    ///
    /// A [subnet place](crate::NetBuilder::subnet_place)'s subnet is part
    /// of the net, and is copied with it, at every depth: the factory builds
    /// the copy's subnets, the marking fills them, and each is then given
    /// what this one's subnet has beyond its saved form, as this net is
    /// (every parameter value, every switch, the label limit, the tie-break
    /// and the stepping rules). So every subnet must have been built through
    /// a template, as a saved one must.
    ///
    /// The copy is a new net: a new [`NetId`](crate::NetId), fresh token
    /// ids, an empty log and its change counters at zero, at every level. Its
    /// next firing is numbered one more than the landed and failed firings
    /// its counts record, and so in each net inside it by its own
    /// ([`FiringId`]). Changing one changes nothing in the other. A
    /// firing reserved or in flight here, its transition function still
    /// running included, was never made there: its tokens are in their
    /// places, a token that carries nets with its nets as they were before
    /// the transition function wrote into them. It is what
    /// [`Nested::duplicate`](crate::Nested::duplicate) is for a `Net`, and
    /// what a token type's own `duplicate` calls for each net it owns.
    ///
    /// ```
    /// use petritype::{NetBuilder, Params, Templates};
    ///
    /// let mut templates = Templates::new();
    /// templates.register("Queue", |_: &Params| {
    ///     let mut b = NetBuilder::new();
    ///     let queue = b.place::<String>("Queue");
    ///     b.serializable(queue);
    ///     b.port(queue);
    ///     b.build()
    /// });
    /// let mut net = templates.build("Queue", &Params::new())?;
    /// let queue = net.place_ref::<String>("Queue").expect("a place of strings");
    /// net.put(queue, "Ada".to_owned());
    ///
    /// let duplicate = net.duplicate()?;
    /// assert_eq!(duplicate.export_marking()?, net.export_marking()?);
    /// assert_eq!(duplicate.state_counter(), 0);
    /// net.put(queue, "Bram".to_owned());
    /// assert_eq!(duplicate.count(duplicate.place_named("Queue").unwrap()), 1, "independent");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::NoTemplate`] for a net no template built; whatever
    /// [`export_marking`](Net::export_marking) refuses, every reason told; and
    /// [`NetError::RebuildFailed`] if the factory fails this time, builds a
    /// net with another value of a parameter than this one was built with, or
    /// its net does not take the marking back.
    pub fn duplicate(&self) -> Result<Net, NetError> {
        let stamp = self.stamp.as_ref().ok_or(NetError::NoTemplate)?;
        let marking = self.export_marking()?;
        let rebuild = |source: BoxedError| NetError::RebuildFailed {
            template: stamp.name.clone(),
            source,
        };

        let built_with = self.wire_params(|slot| &slot.built_with);
        let mut given = stamp.params.clone();
        given.extend(built_with.map_err(|error| rebuild(error.into()))?);
        let mut duplicate = build_stamped(&stamp.name, &stamp.factory, &given).map_err(rebuild)?;
        // As a restore of a save holds it.
        let otherwise = duplicate.built_with_another(|slot| {
            let own = param_slot(&self.params, &slot.name)?;
            (own.type_id == slot.type_id).then(|| ErasedToken::clone(&own.built_with))
        });
        if let Some(otherwise) = otherwise {
            return Err(rebuild(otherwise.into()));
        }
        duplicate.clear_counts();
        let decoded = duplicate
            .judge_load(&Form::of_marking(&marking))
            .map_err(|reasons| rebuild(CommandError::first_of_a_load(reasons).into()))?;
        duplicate.load(decoded, |duplicate| {
            duplicate.copy_settings(self);
            duplicate.number_firings_by_its_counts();
            // A clock of its own, a copy of the one the net goes by, which
            // the nets inside the duplicate go by.
            duplicate.clock.take_copy_of(&self.clock);
            duplicate.share_clock_in_subnets();
            // What it waits for starts over on that clock.
            duplicate.restart_waits();
            duplicate.forget_setup();
        });
        // Nor does its record hold that it was loaded.
        duplicate.forget_setup();
        Ok(duplicate)
    }

    // ----- internals ------------------------------------------------------

    /// What a duplicate takes from the net it copies beyond the marking, here
    /// and in every subnet: every parameter value, every switch and count,
    /// every stepping rule, the label limit and the tie-break.
    ///
    /// Both nets came from one factory, so they have the same parameter
    /// types, transitions and places; a duplicate of a factory that built
    /// something else this time keeps what still fits.
    fn copy_settings(&mut self, original: &Net) {
        for slot in &original.params {
            if let Some(index) = param_slot_index(&self.params, &slot.name)
                && self.params[index].type_id == slot.type_id
            {
                self.params[index].set(slot.clone_value());
                if !slot.was_changed() {
                    self.params[index].take_as_built();
                }
            }
        }
        self.settle_limits();
        for slot in &original.transitions {
            if let Some(transition) = self.transition_named(&slot.name) {
                let copy = &mut self.transitions[transition.0 as usize];
                copy.switched_on = slot.switched_on;
                copy.counts = landed_counts(slot.counts.landed, slot.counts.failed);
            }
        }
        for slot in original.places.iter().filter(|slot| slot.meta.holds_nets()) {
            if let Some(place) = self.place_named(&slot.meta.name) {
                let meta = &mut self.places[place.0 as usize].meta;
                if meta.holds_nets() {
                    meta.stepping = slot.meta.stepping;
                }
            }
        }
        self.label_limit = original.label_limit;
        // A subnet is part of its net, and is copied as the net is.
        for slot in &original.places {
            let Some(subnet) = slot.subnet.as_deref() else {
                continue;
            };
            let Some(place) = self.place_named(&slot.meta.name) else {
                continue;
            };
            if let Some(copy) = self.places[place.0 as usize].subnet.as_deref_mut() {
                copy.net.copy_settings(&subnet.net);
            }
        }
        // Parameters and switches written all at once.
        self.mark_all();
    }

    /// The `value` of every parameter, by its name: the present one or the
    /// one the net was built with.
    fn wire_params(
        &self,
        value: impl Fn(&ParamSlot) -> &ErasedToken,
    ) -> Result<Params, serde_json::Error> {
        let mut params = Params::new();
        for slot in &self.params {
            params.insert(slot.name.clone(), (slot.form.to_json)(&**value(slot))?);
        }
        Ok(params)
    }

    /// Empties the log and zeroes the change counter of a net that was just
    /// made (restored or duplicated), and of every subnet in it, so that it
    /// starts, as a freshly built net does, with nothing to report. Its
    /// counts are what the save or the original gave it.
    fn forget_setup(&mut self) {
        self.state_counter = 0;
        self.forget_events();
        for slot in &mut self.places {
            if let Some(subnet) = slot.subnet.as_deref_mut() {
                subnet.net.forget_setup();
            }
        }
    }

    /// Takes the parameters of a net just restored from `form` as what it was
    /// built with, where the form says no other
    /// ([`take_as_built`](ParamSlot::take_as_built)), and so in every subnet
    /// by its own entry.
    fn take_params_as_built(&mut self, form: &Map<String, Value>) {
        if !form.contains_key(BUILT_WITH) {
            self.params.iter_mut().for_each(ParamSlot::take_as_built);
        }
        for slot in &mut self.places {
            let Some(subnet) = slot.subnet.as_deref_mut() else {
                continue;
            };
            let entry = form.get("marking").and_then(|m| m.get(&slot.meta.name));
            if let Some(entry) = entry.and_then(|e| e.get(0)).and_then(Value::as_object) {
                subnet.net.take_params_as_built(entry);
            }
        }
    }

    /// Numbers the next firing chosen here one more than the landed and
    /// failed firings its counts record, summed over its transitions, and so
    /// in every subnet, at any depth, by its own counts; a net a token
    /// carries was numbered as it was restored itself. What a factory fired
    /// as it built the net is counted only where the counts, given back by
    /// now, record it. Nothing is in flight in a net just made.
    fn number_firings_by_its_counts(&mut self) {
        self.next_firing = self.after_its_counts();
        for slot in &mut self.places {
            if let Some(subnet) = slot.subnet.as_deref_mut() {
                subnet.net.number_firings_by_its_counts();
            }
        }
    }

    /// One more than the landed and failed firings this net's counts record,
    /// summed over its transitions.
    pub(crate) fn after_its_counts(&self) -> FiringId {
        let ended = self.transitions.iter().fold(0_u64, |sum, slot| {
            sum.saturating_add(slot.counts.landed)
                .saturating_add(slot.counts.failed)
        });
        FiringId::new(ended.saturating_add(1))
    }

    /// Every count at zero, here and in every subnet: what a factory fired
    /// as it built a net that is restored or duplicated is setup, and is not
    /// counted.
    fn clear_counts(&mut self) {
        for slot in &mut self.transitions {
            slot.counts = Counts::default();
        }
        for slot in &mut self.places {
            if let Some(subnet) = slot.subnet.as_deref_mut() {
                subnet.net.clear_counts();
            }
        }
    }

    /// This net in its saved form, as a JSON value, or why it has none: a
    /// subnet's entry in the marking of the net around it
    /// ([`export_marking`](Net::export_marking)). One that no template built
    /// has none there, since no restore could build it.
    pub(crate) fn saved_value(&self) -> Result<serde_json::Value, BoxedError> {
        self.stamp.as_ref().ok_or(NetError::NoTemplate)?;
        Ok(serde_json::to_value(self.saved()?)?)
    }

    /// What `Serialize` writes, or why it cannot.
    fn saved(&self) -> Result<Saved<'_>, BoxedError> {
        let template = self.template();
        // What a net was built with is what its template is handed.
        let changed = template.is_some() && self.params.iter().any(ParamSlot::was_changed);
        let built_with = changed.then(|| self.wire_params(|slot| &slot.built_with));
        Ok(Saved {
            template,
            marking: self.export_marking()?,
            params: self.wire_params(|slot| &slot.value)?,
            built_with: built_with.transpose()?,
            switched_on: self
                .transitions
                .iter()
                .map(|slot| (slot.name.as_str(), slot.switched_on))
                .collect(),
            stepping: self
                .places
                .iter()
                .filter(|slot| slot.meta.holds_nets())
                .map(|slot| (slot.meta.name.as_str(), slot.meta.stepping))
                .collect(),
            // Landed work alone: a firing in flight is saved as not
            // launched, its tokens in their places.
            counts: self
                .transitions
                .iter()
                .filter(|slot| slot.counts.landed > 0 || slot.counts.failed > 0)
                .map(|slot| {
                    let saved = SavedCounts {
                        landed: slot.counts.landed,
                        failed: slot.counts.failed,
                    };
                    (slot.name.as_str(), saved)
                })
                .collect(),
        })
    }
}

/// The counts of a transition with `landed` firings landed and `failed`
/// failed and none in flight: what a save or a duplicate gives back.
pub(crate) fn landed_counts(landed: u64, failed: u64) -> Counts {
    Counts {
        reserved: landed.saturating_add(failed),
        launched: landed.saturating_add(failed),
        landed,
        failed,
    }
}

/// A net in its saved form: `{"template": .., "marking": {..}, "params":
/// {..}, "built_with": {..}, "switched_on": {..}, "stepping": {..},
/// "counts": {..}}`
/// (PROTOCOL.md §12.5 on the wire).
///
/// `template` is the name of the template that built it, left out where none
/// did; `marking` is
/// [`Net::export_marking`]; `params` the current value of every parameter,
/// by name; `built_with` the value each had as the net was built, every
/// one, and written only where a template built the net and one differs from
/// the present ([`Net::param_built_with`]); `switched_on` every transition's switch, by
/// name; `stepping` the [`Stepping`] rule of every place that holds nets, a
/// subnet place among them, by name, and `{}` for none; and `counts` the
/// landed and failed firings of every transition with either above zero,
/// `{"Sit": {"landed": 2, "failed": 0}}`, and `{}` for none: a save holds
/// only landed work, so what is in flight is not in it. Places, parameters
/// and transitions print in name order, and the stepping rules in the order
/// their places are declared; in a JSON value, as of a subnet or from
/// [`Net::to_json`], all print in the order `serde_json` keeps, by name
/// unless its `preserve_order` is on.
///
/// It is an error, not a quiet loss, to serialise a net that could not be
/// brought back: one with a place that is not serializable, one with a token
/// whose JSON reads back as another ([`NetError::CannotSerialize`]), or one that
/// holds a net that no template built ([`NetError::NoTemplate`]), in a token
/// ([`NetError::CannotSerialize`]) or in a [subnet
/// place](crate::NetBuilder::subnet_place)
/// ([`NetError::CannotSaveSubnet`]). A net that no template built is itself
/// saved, and loaded into one built by the same code
/// ([`Net::load_saved`]). A firing in flight is saved as
/// not launched, its tokens in their places. A subnet is
/// written inside `marking`, under its place, in this same form.
/// A token type that owns a net derives `Serialize` as usual and gets the
/// net in this form under the field's name.
impl serde::Serialize for Net {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if ASIDE.get().is_some() {
            return serializer.serialize_unit();
        }
        if IN_A_SAVE.get() && self.stamp.is_none() {
            return Err(S::Error::custom(NetError::NoTemplate));
        }
        self.saved()
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

/// A net from its saved form, rebuilt by its template from the registry in
/// [scope](Templates::scope); see [`Templates::restore`] for what it does
/// and in what order.
///
/// The saved `built_with`, or `params` where there is none, is handed to
/// the factory, whose net must have been built with exactly that
/// ([`NetError::BuiltOtherwise`]), and `params` then set on what it built.
/// A form that does not load is an error that tells every reason, as a
/// refused [`Net::import_marking`] does: an unknown name, or a value of the
/// wrong shape, among them. Nothing is taken from the template, which may
/// have changed since the save: a form gives `template`, without which there
/// is no net to build, and every other key but `built_with` and
/// `counts`, every parameter, in `built_with` too where it gives that,
/// every transition's switch, the stepping rule of every place that holds
/// nets and an entry for every subnet place, or is refused with all it
/// leaves out ([`NetError::IncompleteSave`]). Any other place left out of
/// `marking` loads empty, and a transition left out of `counts` has none. A
/// key other than those seven is refused.
impl<'de> serde::Deserialize<'de> for Net {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Net, D::Error> {
        let form = Map::<String, Value>::deserialize(deserializer)?;
        if let Some(NetsRead { nets, texts }) = ASIDE.get() {
            ASIDE.set(Some(NetsRead {
                nets: nets + 1,
                texts: texts + form.values().map(crate::json_form::texts_in).sum::<usize>(),
            }));
            return crate::NetBuilder::new().build().map_err(D::Error::custom);
        }
        let Some(template) = form.get("template").and_then(Value::as_str) else {
            return Err(D::Error::custom(
                "a saved net names the template that rebuilds it, and this one names none: build \
                 the net and load the saved form into it",
            ));
        };
        let factory = in_scope(template).map_err(D::Error::custom)?;
        restored(template, &factory, &form)
            .map_err(|why| D::Error::custom(format!("template {template:?}: {why}")))
    }
}

/// A net built by `factory` and given back what `form` saved of it, or why
/// it is not, in words.
fn restored(template: &str, factory: &Factory, form: &Map<String, Value>) -> Result<Net, String> {
    let built_with = form.get(BUILT_WITH).or_else(|| form.get("params"));
    let given = built_with.and_then(Value::as_object).cloned();
    let mut net = build_stamped(template, factory, &given.unwrap_or_default())
        .map_err(|error| words_without_ids(&*error))?;
    net.clear_counts();
    let decoded = net
        .judge_load(&Form::of_saved(form))
        .map_err(|reasons| words_of_a_load(&reasons))?;
    net.load(decoded, |net| {
        net.take_params_as_built(form);
        net.number_firings_by_its_counts();
        net.forget_setup();
    });
    // Nor does its record hold that it was loaded.
    net.forget_setup();
    Ok(net)
}
