//! Parameters: named values a net carries that are not tokens (DESIGN §10).
//!
//! Python petritype injected run-varying values (tuning constants, say) into
//! a transition as `kwargs`, and changed them at run time with `SetParam`,
//! without adding a node to the diagram. A net parameter is the same in
//! Rust: a value with a name, given with
//! [`NetBuilder::param`](crate::NetBuilder::param), asked for by a
//! transition with [`Param<T>`], which hands the transition function a
//! **clone** of the net's current value, and, when its type is a [key
//! type](crate::KeyType) or an `Option` of one, named by a standard filter
//! in place of a fixed value ([`Parameter`](crate::Parameter)).
//!
//! ```
//! # use petritype::{Lent, NetBuilder, Param, TakeArc};
//! let mut b = NetBuilder::new();
//! let paths = b.place::<String>("Paths");
//! let pages = b.place::<String>("Pages");
//! b.param("host", "https://example.org".to_owned());
//! b.transition(
//!     "Fetch",
//!     (TakeArc::new(paths).named("paths"), Param::<String>::named("host")),
//!     (pages.named("pages"),),
//!     |path: Lent<String>, host: String| (format!("{host}/{path}"),),
//! );
//! # let net = b.build()?;
//! # Ok::<(), petritype::BuildError>(())
//! ```
//!
//! A parameter is data: a save keeps its value, and a reader of the wire is
//! shown it. A live thing, a connection say, is made by the transition
//! function from details held in parameters, and a secret is no parameter's
//! value.
//!
//! A parameter is found by its name, so two parameters of one type need no
//! newtypes. It is not a place and not an arc: it never appears in
//! [`Net::arcs`](crate::Net::arcs), never affects [whether a transition is
//! enabled](crate::Net::enabled) but through a guard or a filter that
//! reads it, and is never consumed, restored or reported in an event other
//! than [`Event::ParamChanged`](crate::Event::ParamChanged).

use std::any::{TypeId, type_name};
use std::fmt;
use std::marker::PhantomData;
use std::sync::OnceLock;

use crate::arc::{InputArc, InputSpec, Reads, owned_token};
use crate::erased::ErasedCursor;
use crate::keys::{ErasedKeyType, KeyKind, KeyValue, erased_key_type};
use crate::place::{CloneFn, ErasedToken};
#[cfg(feature = "serde")]
use crate::place::{FromJsonFn, ToJsonFn};
#[cfg(feature = "serde")]
use crate::read_back::{NotKept, Order};
use crate::sealed::ArcSealed;
use crate::wiring::Extract;

/// One input position of a transition that is not a place: the transition
/// function is handed a clone of the net's current value of the parameter
/// named here, of type `T`.
///
/// Written `Param::<T>::named("scale")` in an input tuple, beside the arcs:
///
/// ```
/// # use petritype::{Lent, NetBuilder, Param, TakeArc};
/// # let mut b = NetBuilder::new();
/// # let inbox = b.place::<u32>("Inbox");
/// # let out = b.place::<u32>("Out");
/// b.param("scale", 3_u32);
/// b.transition(
///     "Scale",
///     (TakeArc::new(inbox).named("inbox"), Param::<u32>::named("scale")),
///     (out.named("out"),),
///     |n: Lent<u32>, scale: u32| (*n * scale,),
/// );
/// # let net = b.build()?;
/// # Ok::<(), petritype::BuildError>(())
/// ```
///
/// The net must have a parameter of that name and of type `T`: a name it
/// does not have is a [`BuildError::MissingParam`](crate::BuildError::MissingParam),
/// and one of another type a
/// [`BuildError::ParamTypeMismatch`](crate::BuildError::ParamTypeMismatch).
///
/// # What the transition function receives
///
/// A clone, taken when the firing is launched. The transition function may
/// run on another thread and cannot borrow the net, and a
/// [`set_param`](crate::Net::set_param) between the launch and the landing
/// must not change what an airborne function is working with. A
/// parameter with heavy fields puts them in an `Arc`, as a token does, which
/// serde writes with its `rc` feature.
///
/// # Bounds
///
/// `T: Clone + Send + Sync + 'static`, and those of
/// [`NetBuilder::param`](crate::NetBuilder::param), which gives the net the
/// parameter asked for. Not `Debug`: nothing in the engine prints a value. A
/// visualiser is told the name and the type name
/// ([`TransitionInfo::params`](crate::TransitionInfo::params)) and no more.
pub struct Param<T> {
    name: String,
    of: PhantomData<fn() -> T>,
}

impl<T> Param<T> {
    /// Asks for the net parameter named `name`, of type `T`, given with
    /// [`NetBuilder::param`](crate::NetBuilder::param).
    pub fn named(name: impl Into<String>) -> Self {
        Param {
            name: name.into(),
            of: PhantomData,
        }
    }

    /// The name of the parameter asked for.
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Hand-written, like the arc handles': a `Param<T>` is a declaration, not a
/// value, so it is cloned and printed whatever `T` is, a `T` that is
/// deliberately not `Debug` included.
impl<T> Clone for Param<T> {
    fn clone(&self) -> Self {
        Param::named(self.name.clone())
    }
}

impl<T> fmt::Debug for Param<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Param<{}>({:?})", type_name::<T>(), self.name)
    }
}

/// The parameter is handed over as one owned token, exactly as a
/// [`TakeArc`](crate::TakeArc) is: the launch cloned the net's value into it.
impl<T: Clone + Send + Sync + 'static> ArcSealed for Param<T> {
    type Arg<'a> = T;

    fn extract(inputs: &mut ErasedCursor<'_, '_>) -> T {
        owned_token::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        out.push(InputSpec::Param {
            name: self.name.clone(),
            type_id: TypeId::of::<T>(),
            type_name: type_name::<T>(),
        });
    }
}

impl<T: Clone + Send + Sync + 'static> InputArc for Param<T> {}

/// An async function is handed the parameter's clone as a function on a
/// thread is.
impl<T: Clone + Send + Sync + 'static> crate::sealed::AsyncArcSealed for Param<T> {
    type Owned = T;

    fn extract_owned(inputs: &mut crate::erased::OwnedCursor<'_>) -> T {
        crate::arc::owned_value::<T>(inputs.take())
    }
}

/// A parameter fills a field of its own type in a struct of inputs, as a
/// [`TakeArc`](crate::TakeArc) does: `prices: Param::named("prices")`.
impl<T: Clone + Send + Sync + 'static> Reads<T> for Param<T> {}

impl<'a, T: Clone + Send + Sync + 'static> Extract<'a, T> for Param<T> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> T {
        <Param<T> as ArcSealed>::extract(inputs)
    }
}

/// One parameter as the net holds it: its name, its value erased, the
/// cloner that copies it for a transition function and, under `serde`, how a
/// save and a JSON command write and read it.
///
/// The same hand-rolled vtable idea as [`PlaceMeta`](crate::place::PlaceMeta),
/// and the same functions ([`clone_of`](crate::place::clone_of),
/// [`to_finite_json_of`](crate::place::to_finite_json_of),
/// [`from_finite_json_of`](crate::place::from_finite_json_of)) instantiated by the builder,
/// which is the one place `T` is still known.
pub(crate) struct ParamSlot {
    /// The parameter's name, unique among the net's parameters: what a
    /// transition, a filter and a command name it by.
    pub(crate) name: String,
    /// `TypeId::of::<T>()`: what a [`Param<T>`] and a typed read are checked
    /// against.
    pub(crate) type_id: TypeId,
    /// `std::any::type_name::<T>()`, the only thing about a parameter's
    /// value a reader is ever told.
    pub(crate) type_name: &'static str,
    /// The current value. Replaced whole by
    /// [`Net::set_param`](crate::Net::set_param).
    pub(crate) value: ErasedToken,
    /// The value the net was built with, which no set changes: what a
    /// template is handed to build the net again.
    #[cfg(feature = "serde")]
    pub(crate) built_with: ErasedToken,
    /// Whether `value` stands for `built_with`: it was not set since the net
    /// was built, or the net was built again for a form or a copy that says
    /// so ([`take_as_built`](ParamSlot::take_as_built)).
    #[cfg(feature = "serde")]
    as_built: bool,
    /// `clone_of::<T>`: what the launch hands the transition function, and
    /// what a [`Snapshot`](crate::Snapshot) takes a copy with.
    pub(crate) clone: CloneFn,
    /// How it is written as JSON and read back.
    #[cfg(feature = "serde")]
    pub(crate) form: ParamForm,
    /// What its type is to a standard filter, read off the type when the
    /// parameter is given: `Some` for a [key type](crate::KeyType) or an
    /// `Option` of one, whatever the value holds, since
    /// [`set_param`](crate::Net::set_param) refuses another type.
    pub(crate) key_type: Option<ErasedKeyType>,
    /// The value as a standard filter compares it, once it has been read
    /// ([`key`](ParamSlot::key)), and again only after the value is
    /// [set](ParamSlot::set).
    pub(crate) key: OnceLock<Option<KeyValue>>,
}

impl ParamSlot {
    /// A slot holding `value`, of the type `type_id`, under `name`, its key
    /// not read yet.
    pub(crate) fn new(
        name: String,
        type_id: TypeId,
        type_name: &'static str,
        value: ErasedToken,
        clone: CloneFn,
        #[cfg(feature = "serde")] form: ParamForm,
    ) -> ParamSlot {
        ParamSlot {
            name,
            type_id,
            type_name,
            #[cfg(feature = "serde")]
            built_with: ErasedToken::clone(&value),
            #[cfg(feature = "serde")]
            as_built: true,
            value,
            clone,
            #[cfg(feature = "serde")]
            form,
            key_type: erased_key_type(type_id),
            key: OnceLock::new(),
        }
    }

    /// A copy of the current value, for a transition function about to run
    /// or for a [`Snapshot`](crate::Snapshot).
    pub(crate) fn clone_value(&self) -> ErasedToken {
        (self.clone)(&*self.value)
    }

    /// Replaces the value: the one way it changes, so that the key read
    /// from the old one goes with it.
    pub(crate) fn set(&mut self, value: ErasedToken) {
        self.replace(value);
    }

    /// [`set`](ParamSlot::set), handing back the value that was there.
    pub(crate) fn replace(&mut self, value: ErasedToken) -> ErasedToken {
        self.key = OnceLock::new();
        #[cfg(feature = "serde")]
        {
            self.as_built = false;
        }
        std::mem::replace(&mut self.value, value)
    }

    /// Whether a save must say what the net was built with: whether the
    /// value was set since to another than that one, two lists in another
    /// order among them.
    #[cfg(feature = "serde")]
    pub(crate) fn was_changed(&self) -> bool {
        !self.as_built && !(self.form.same)(&*self.value, &*self.built_with, Order::Told)
    }

    /// Of a net just built again from one whose value was what it was built
    /// with: the value stands for that here too, where the two differ at most
    /// in their order, each having been read from JSON for itself. What this
    /// net was built with stays what its template built it with.
    #[cfg(feature = "serde")]
    pub(crate) fn take_as_built(&mut self) {
        self.as_built = (self.form.same)(&*self.value, &*self.built_with, Order::Any);
    }

    /// The kind of key a standard filter compares it as: its type's, for
    /// a [key type](crate::KeyType) or an `Option` of one, whatever it
    /// holds now. `None` for a parameter of any other type, whether or not
    /// it may cross a wire.
    pub(crate) fn key_kind(&self) -> Option<KeyKind> {
        self.key_type.map(|key_type| key_type.kind)
    }

    /// Whether `value`, one of its type, which is a [key type](crate::KeyType) or
    /// an `Option` of one, is `None`, which no key can be compared with. False for
    /// a parameter of any other type.
    pub(crate) fn is_none(&self, value: &(dyn std::any::Any + Send + Sync)) -> bool {
        self.key_type
            .is_some_and(|key_type| key_type.read(value).is_none())
    }

    /// The value as a key value, what a standard filter compares a key
    /// with: the value itself for a parameter whose type is a key type.
    /// `None` for an `Option` of one that holds `None`, which can be compared with
    /// no key, and for a parameter of any other type. Read once per value.
    pub(crate) fn key(&self) -> Option<&KeyValue> {
        self.key
            .get_or_init(|| {
                self.key_type
                    .and_then(|key_type| key_type.read(&*self.value))
            })
            .as_ref()
    }
}

/// Cloning a slot clones its value through the recorded cloner: a parameter
/// type is always `Clone`, so unlike a place this can never fail.
impl Clone for ParamSlot {
    fn clone(&self) -> Self {
        ParamSlot {
            name: self.name.clone(),
            type_id: self.type_id,
            type_name: self.type_name,
            value: self.clone_value(),
            #[cfg(feature = "serde")]
            built_with: ErasedToken::clone(&self.built_with),
            #[cfg(feature = "serde")]
            as_built: self.as_built,
            clone: self.clone,
            #[cfg(feature = "serde")]
            form: self.form,
            key_type: self.key_type,
            // The copy's key is read from the copy, when a filter asks.
            key: OnceLock::new(),
        }
    }
}

/// The name and the type name, never the value: there is no `Debug` bound on
/// one (DESIGN §10).
impl fmt::Debug for ParamSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParamSlot")
            .field("name", &self.name)
            .field("type_name", &self.type_name)
            .finish_non_exhaustive()
    }
}

/// Where the parameter of this name is, if the net has one.
///
/// A linear scan: a net has a handful of parameters at most. The index
/// rather than the slot, because replacing a value needs a `&mut` that a
/// shared lookup cannot hand back.
pub(crate) fn param_slot_index(params: &[ParamSlot], name: &str) -> Option<usize> {
    params.iter().position(|slot| slot.name == name)
}

/// The slot holding the parameter of this name, if the net has one.
pub(crate) fn param_slot<'p>(params: &'p [ParamSlot], name: &str) -> Option<&'p ParamSlot> {
    Some(&params[param_slot_index(params, name)?])
}

/// The current value of the parameter named `name`, downcast; `None` for a
/// name the net has no parameter by, or one of another type than `T`.
///
/// Written once because both [`Net::param`](crate::Net::param) and
/// [`Snapshot::param`](crate::Snapshot::param) are this function.
pub(crate) fn param_of<'p, T: 'static>(params: &'p [ParamSlot], name: &str) -> Option<&'p T> {
    param_slot(params, name)?.value.downcast_ref::<T>()
}

/// How a parameter of one type is written into a save, and as a JSON command
/// carries it, and read back.
#[cfg(feature = "serde")]
#[derive(Clone, Copy)]
pub(crate) struct ParamForm {
    pub(crate) to_json: ToJsonFn,
    pub(crate) from_json: FromJsonFn,
    /// Why a save does not keep a value, `None` where it does; a value of
    /// another type is not judged.
    pub(crate) not_kept: fn(&dyn std::any::Any) -> Option<NotKept>,
    /// Whether two values of the type are one, by all their `Serialize`
    /// tells.
    pub(crate) same: fn(&dyn std::any::Any, &dyn std::any::Any, Order) -> bool,
}

#[cfg(feature = "serde")]
impl ParamForm {
    /// The form of `T`, as the protocol writes it: a length, a
    /// [`Duration`](std::time::Duration), as a number of seconds, and an
    /// instant, a [`SystemTime`](crate::SystemTime), as its text,
    /// `YYYY-MM-DDTHH:MM:SS.mmmZ`, or `null` for the `None` of an `Option` of
    /// one; any other type as serde writes it.
    pub(crate) fn of<T>() -> ParamForm
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
    {
        let (to_json, from_json) = json_codecs::<T>();
        ParamForm {
            to_json,
            from_json,
            not_kept: |value| {
                let (to_json, from_json) = json_codecs::<T>();
                crate::read_back::not_kept(value.downcast_ref::<T>()?, to_json, from_json)
            },
            same: |one, other, order| match (one.downcast_ref::<T>(), other.downcast_ref::<T>()) {
                (Some(one), Some(other)) => crate::read_back::same(one, other, order),
                _ => false,
            },
        }
    }
}

/// The two halves of [`ParamForm::of`].
#[cfg(feature = "serde")]
fn json_codecs<T>() -> (ToJsonFn, FromJsonFn)
where
    T: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
{
    let of = TypeId::of::<T>();
    if of == TypeId::of::<std::time::Duration>() {
        (length_to_json, length_from_json)
    } else if of == TypeId::of::<crate::SystemTime>() {
        (instant_to_json, instant_from_json)
    } else if of == TypeId::of::<Option<crate::SystemTime>>() {
        (instant_or_none_to_json, instant_or_none_from_json)
    } else {
        (
            crate::place::to_finite_json_of::<T>,
            crate::place::from_finite_json_of::<T>,
        )
    }
}

/// A length as a number of seconds, a whole number of them past 2^53 that an
/// `i64` holds written as one, since an `f64` does not hold every such.
#[cfg(feature = "serde")]
fn length_to_json(value: &dyn std::any::Any) -> Result<serde_json::Value, serde_json::Error> {
    Ok(value
        .downcast_ref::<std::time::Duration>()
        .map_or(serde_json::Value::Null, |length| {
            match i64::try_from(length.as_secs()) {
                Ok(seconds) if seconds > EXACT_SECONDS && length.subsec_nanos() == 0 => {
                    serde_json::Value::from(seconds)
                }
                _ => serde_json::Value::from(length.as_secs_f64()),
            }
        }))
}

/// The largest number up to which an `f64` holds every whole number: 2^53.
#[cfg(feature = "serde")]
const EXACT_SECONDS: i64 = 1 << f64::MANTISSA_DIGITS;

/// A length from a number of seconds, 0 or more, a whole one an `i64` holds
/// kept as it is.
#[cfg(feature = "serde")]
fn length_from_json(
    value: serde_json::Value,
) -> Result<crate::place::BoxedToken, serde_json::Error> {
    let whole = value
        .as_i64()
        .and_then(|seconds| u64::try_from(seconds).ok());
    whole
        .map(std::time::Duration::from_secs)
        .or_else(|| {
            let seconds = value.as_f64().filter(|seconds| *seconds >= 0.0)?;
            std::time::Duration::try_from_secs_f64(seconds).ok()
        })
        .map(|length| Box::new(length) as crate::place::BoxedToken)
        .ok_or_else(|| {
            serde::de::Error::custom(format!(
                "a length is a number of seconds, 0 or more, not {value}"
            ))
        })
}

/// An instant as its text.
#[cfg(feature = "serde")]
fn instant_to_json(value: &dyn std::any::Any) -> Result<serde_json::Value, serde_json::Error> {
    Ok(value
        .downcast_ref::<crate::SystemTime>()
        .map_or(serde_json::Value::Null, |instant| {
            serde_json::Value::from(crate::clock::written(*instant))
        }))
}

/// An instant from its text.
#[cfg(feature = "serde")]
fn instant_from_json(
    value: serde_json::Value,
) -> Result<crate::place::BoxedToken, serde_json::Error> {
    value
        .as_str()
        .and_then(crate::clock::read_written)
        .map(|instant| Box::new(instant) as crate::place::BoxedToken)
        .ok_or_else(|| {
            serde::de::Error::custom(format!(
                "an instant is written YYYY-MM-DDTHH:MM:SS.mmmZ, not {value}"
            ))
        })
}

/// An instant as its text, or `null` for none.
#[cfg(feature = "serde")]
fn instant_or_none_to_json(
    value: &dyn std::any::Any,
) -> Result<serde_json::Value, serde_json::Error> {
    match value.downcast_ref::<Option<crate::SystemTime>>() {
        Some(Some(instant)) => instant_to_json(instant),
        _ => Ok(serde_json::Value::Null),
    }
}

/// An instant from its text, or none from `null`.
#[cfg(feature = "serde")]
fn instant_or_none_from_json(
    value: serde_json::Value,
) -> Result<crate::place::BoxedToken, serde_json::Error> {
    let instant = match value {
        serde_json::Value::Null => None,
        text => instant_from_json(text)?
            .downcast_ref::<crate::SystemTime>()
            .copied(),
    };
    Ok(Box::new(instant))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;
    use std::sync::Arc;

    #[test]
    fn a_param_handle_does_not_depend_on_t() {
        fn assert_handle<H: Clone + Send + Sync + fmt::Debug>() {}

        // `Rc<u32>` is neither `Send` nor `Sync`, and the handle is both
        // regardless: it carries no `T` at all.
        assert_handle::<Param<Rc<u32>>>();
    }

    #[test]
    fn a_param_describes_itself_by_name_and_type() {
        #[derive(Clone)]
        struct Speed;

        let mut specs = Vec::new();
        ArcSealed::describe(&Param::<Speed>::named("speed"), &mut specs);
        assert_eq!(
            specs,
            [InputSpec::Param {
                name: "speed".to_owned(),
                type_id: TypeId::of::<Speed>(),
                type_name: type_name::<Speed>(),
            }],
        );
    }

    #[test]
    fn debug_names_the_type_and_the_name_and_nothing_else() {
        struct Speed;
        let printed = format!("{:?}", Param::<Speed>::named("key"));
        assert!(
            printed.contains("Speed") && printed.contains("\"key\""),
            "{printed}"
        );
    }

    /// A slot holding `value`, as [`NetBuilder::param`](crate::NetBuilder::param)
    /// gives it.
    #[cfg(feature = "serde")]
    fn slot<T>(value: T) -> ParamSlot
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Clone + Send + Sync + 'static,
    {
        ParamSlot::new(
            "p".into(),
            TypeId::of::<T>(),
            type_name::<T>(),
            Arc::new(value),
            crate::place::clone_of::<T>,
            ParamForm::of::<T>(),
        )
    }

    #[cfg(not(feature = "serde"))]
    fn slot<T: Clone + Send + Sync + 'static>(value: T) -> ParamSlot {
        ParamSlot::new(
            "p".into(),
            TypeId::of::<T>(),
            type_name::<T>(),
            Arc::new(value),
            crate::place::clone_of::<T>,
        )
    }

    /// A parameter of a key type is compared as itself; `None` of an
    /// `Option` of one has no key value.
    #[test]
    fn a_key_typed_parameter_is_its_own_key_value() {
        assert_eq!(slot(20.5_f64).key(), Some(&KeyValue::Float(20.5)));
        assert_eq!(slot(7_u8).key(), Some(&KeyValue::Int(7)));
        assert_eq!(slot(-3_i64).key(), Some(&KeyValue::Int(-3)));
        assert_eq!(
            slot("north".to_owned()).key(),
            Some(&KeyValue::from("north"))
        );
        assert_eq!(
            slot("south".to_owned()).key(),
            Some(&KeyValue::from("south"))
        );
        assert_eq!(slot(false).key(), Some(&KeyValue::Bool(false)));
        assert_eq!(slot(Some(true)).key(), Some(&KeyValue::Bool(true)));
        assert_eq!(slot(None::<i64>).key(), None);
    }

    /// A parameter's kind is read off its type, so one that holds `None`
    /// has the kind of what it may hold, and keeps it as its value is set
    /// to `Some` and back, and in a copy, while its key value follows the
    /// value.
    #[test]
    fn a_parameter_s_kind_is_its_type_s_whatever_it_holds() {
        assert_eq!(slot("north".to_owned()).key_kind(), Some(KeyKind::Str));
        assert_eq!(slot(7_u8).key_kind(), Some(KeyKind::Int));
        assert_eq!(slot(true).key_kind(), Some(KeyKind::Bool));
        assert_eq!(slot(None::<String>).key_kind(), Some(KeyKind::Str));
        assert_eq!(slot(None::<i32>).key_kind(), Some(KeyKind::Int));
        assert_eq!(slot(None::<f64>).key_kind(), Some(KeyKind::Float));
        assert_eq!(
            slot(None::<Option<i64>>).key_kind(),
            None,
            "an Option of an Option is not a key type"
        );

        let mut nothing_yet = slot(None::<u16>);
        assert_eq!(nothing_yet.key(), None);
        nothing_yet.set(Arc::new(Some(7_u16)));
        assert_eq!(nothing_yet.key(), Some(&KeyValue::Int(7)));
        nothing_yet.set(Arc::new(None::<u16>));
        assert_eq!(nothing_yet.key(), None);
        assert_eq!(nothing_yet.key_kind(), Some(KeyKind::Int));
        assert_eq!(nothing_yet.clone().key_kind(), Some(KeyKind::Int));
    }

    /// A parameter of any other type has no kind and no key value: a type
    /// of the designer's own, and a number type that is not a key type.
    #[test]
    fn a_parameter_of_another_type_has_no_key_value() {
        #[derive(Clone)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        struct Opaque;
        for slot in [slot(Opaque), slot(200_u64), slot(1.5_f32)] {
            assert_eq!(slot.key_kind(), None, "{}", slot.type_name);
            assert_eq!(slot.key(), None, "{}", slot.type_name);
        }
    }

    /// A length of whole seconds past 2^53, which an `f64` need not hold, is
    /// read and written as it is; any other as a number of seconds.
    #[cfg(feature = "serde")]
    #[test]
    fn a_length_of_whole_seconds_is_read_and_written_exactly() {
        use serde_json::json;
        use std::time::Duration;

        let form = ParamForm::of::<Duration>();
        let top = 1_u64 << 53;
        for (read, length, written) in [
            (json!(top + 1), Duration::from_secs(top + 1), json!(top + 1)),
            (
                json!(i64::MAX),
                Duration::from_secs(i64::MAX as u64),
                json!(i64::MAX),
            ),
            (json!(top), Duration::from_secs(top), json!(top as f64)),
            (json!(60), Duration::from_secs(60), json!(60.0)),
            (json!(1.5), Duration::from_millis(1500), json!(1.5)),
        ] {
            let kept = (form.from_json)(read).unwrap();
            assert_eq!(kept.downcast_ref::<Duration>(), Some(&length));
            assert_eq!((form.to_json)(&length).unwrap(), written);
        }
        let parts = Duration::new(top + 2, 500_000_000);
        assert!((form.to_json)(&parts).unwrap().is_f64());
        // Past what an `i64` holds, the number nearest to it.
        let longer = Duration::from_secs((1 << 63) + 1);
        assert!((form.to_json)(&longer).unwrap().is_f64());
        for refused in [
            json!(-1),
            json!(-0.5),
            json!(u64::MAX),
            json!(1e300),
            json!("60"),
        ] {
            assert!((form.from_json)(refused.clone()).is_err(), "{refused}");
        }
    }

    /// A parameter has no kind and no key value either when its type is not a key type, whatever its JSON form is: a
    /// number, a string, true or false.
    #[cfg(feature = "serde")]
    #[test]
    fn the_json_form_of_another_type_gives_a_parameter_no_key_value() {
        use serde::Serialize;
        use serde_json::json;

        #[derive(Clone, Serialize, serde::Deserialize)]
        struct Threshold(u32);
        #[derive(Clone, Serialize, serde::Deserialize)]
        struct Season(String);
        #[derive(Clone, Serialize, serde::Deserialize)]
        struct Open(bool);

        for (slot, json) in [
            (slot(Threshold(200)), json!(200)),
            (slot(Season("Autumn".to_owned())), json!("Autumn")),
            (slot(Open(true)), json!(true)),
            (slot(200_u64), json!(200)),
        ] {
            assert_eq!(
                (slot.form.to_json)(&*slot.value).unwrap(),
                json,
                "its JSON form"
            );
            assert_eq!(slot.key_kind(), None, "{}", slot.type_name);
            assert_eq!(slot.key(), None, "{}", slot.type_name);
        }
        assert_eq!(
            slot(200_u32).key(),
            Some(&KeyValue::Int(200)),
            "a key type is its own key value"
        );
    }
}
