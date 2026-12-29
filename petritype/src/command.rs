//! External input with the types forgotten: [`Command`] and [`Net::apply`].
//!
//! The module is private and everything public in it is re-exported from the
//! crate root, so the narrative lives on [`Command`] itself rather than here.

use std::any::Any;
use std::fmt;

use crate::amount_writes::AmountAct;
#[cfg(feature = "serde")]
use crate::amount_writes::Unfit;
use crate::control::Value;
#[cfg(feature = "serde")]
use crate::encapsulated::{ADD, REPLACE, SET};
use crate::error::{CommandError, NetError};
use crate::firing::{Firing, Launch, Reservation};
#[cfg(feature = "serde")]
use crate::ids::FiringId;
use crate::ids::{NetId, PlaceId, PlaceRef, QuantityRef, TokenId, TransitionId};
use crate::net::Net;
#[cfg(feature = "serde")]
use crate::outside::{Leaving, TokenWrite};
use crate::place::{ErasedToken, box_all, store_all};
use crate::quantity::Quantity;
use crate::quantity_place::AnyAmount;

/// The type name to blame in a [`NetError::TypeMismatch`](crate::NetError::TypeMismatch)
/// raised on this route.
///
/// An erased token knows its [`TypeId`](std::any::TypeId), which is what the
/// check compares, but a `TypeId` cannot be turned back into a name, and the
/// value has forgotten the `T` whose `type_name` the typed methods report. A
/// literal is more honest than a guess: the place's own `expected` is the
/// useful half of the message either way.
pub(crate) const ERASED: &str = "<erased>";

/// An instruction for a net, with the token types forgotten: input that
/// crosses a thread, comes from a source that never knew the types, or is
/// what a [control](crate::control::Control)'s function gives.
///
/// In-process code holding `&mut Net` and a [`PlaceRef<T>`] has
/// [`Net::put`], [`Net::fire`] and the rest, all of which are checked when
/// they compile. `Command` is for the input that *cannot* be: a value sent
/// down a channel from a UI thread, a line read from a file, a message from
/// a scripting layer, a control's answer to a press. Such a sender has no
/// `&mut Net` to call a method on, and often no `T` either, so the
/// instruction becomes data first and is carried out later, by whoever
/// holds the net.
///
/// A `Command` owns its tokens as `Box<dyn Any + Send + Sync>`, so it is
/// `Send + Sync` and crosses a thread boundary; [`Net::apply`] is where the
/// type comes back, by comparing each token's
/// [`TypeId`](std::any::TypeId) with the one its place recorded. It is not
/// `Clone` and not `PartialEq`: an erased token can be neither cloned nor
/// compared without the vtable its place holds. Its `Debug` prints how
/// *many* tokens a batch has rather than what they are, for the same
/// reason.
///
/// The enum is `#[non_exhaustive]`: match with a `_` arm.
///
/// # Typed on the way out, erased on the wire
///
/// The constructors of a write take a `PlaceRef<T>` and `T`s, so an author
/// on the sending side still gets the compile error for putting a `String`
/// in a place of `u32`. Only the value that travels is erased. The variants are
/// public too, for a sender that genuinely has no type to offer (a script,
/// or a decoder) and pays the runtime check instead.
///
/// A command made from a `PlaceRef` carries the [`NetId`] the handle does
/// ([`PlaceRef::net`]): that net and its duplicates apply it, each at its own
/// place, and any other net refuses it as
/// [`NoSuchPlace`](crate::NetError::NoSuchPlace), as
/// [`Net::try_put`] refuses a foreign handle: it never lands on whatever
/// place has that index there. A variant made by hand with `net: None` is
/// judged by the index alone. A [`TransitionId`] carries no net, here as
/// everywhere, so a transition is judged by its index.
///
/// # Applied whole or refused whole
///
/// A refused command changes nothing and emits nothing. An
/// [`Extend`](Command::Extend) whose third token is of the wrong type adds
/// none of the three, and a [`SetTokens`](Command::SetTokens) that is
/// refused does not clear the place on its way out: every token is checked
/// before any of them is written. An applied command is the typed method of
/// the same name, down to the events: the two share one erased path, so
/// they cannot drift.
///
/// # Channels are the caller's concern
///
/// The crate has no inbox type and no channel of its own. A driver drains
/// whatever the caller uses from the `each_round` hook of
/// [`run_indefinitely`](crate::drivers::run_indefinitely), which is called
/// once a round with the same `&mut Net` the loop holds, and the sender
/// wakes the run with its [`RunSignal`](crate::drivers::RunSignal):
///
/// ```
/// # use std::sync::mpsc;
/// # use petritype::{Command, Net};
/// # fn drain(net: &mut Net, inbox: &mpsc::Receiver<Command>) {
/// for command in inbox.try_iter() {
///     if let Err(error) = net.apply(command) {
///         eprintln!("rejected: {error}");
///     }
/// }
/// # }
/// ```
///
/// # Example
///
/// ```
/// use petritype::{Command, Event, Lent, NetBuilder, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let out = b.place::<u32>("Out");
/// b.port(inbox);
/// let double = b
///     .transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,))
///     .id();
/// let mut net = b.build()?;
/// net.record_events(true);
///
/// // What the UI thread sent; what the driver's thread does with it.
/// net.apply(Command::put(inbox, 7))?;
/// assert_eq!(net.count(inbox.id()), 1);
///
/// let token = net.tokens(inbox.id()).next().expect("one token").0;
/// assert_eq!(
///     net.drain_events().collect::<Vec<_>>(),
///     [Event::Added { place: inbox.id(), token, firing: None }],
/// );
///
/// // A fire hands back its firing, at launch.
/// let firing = net.apply(Command::fire(double))?.expect("a fire's firing");
/// net.wait(&[firing])?;
/// assert_eq!(net.count(out.id()), 1);
///
/// // The switch travels the same way.
/// net.apply(Command::switch_off(double))?;
/// assert!(!net.is_switched_on(double));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # The JSON form
///
/// With the `serde` feature, `JsonCommand` is the same instruction with the
/// ids resolved to names and the tokens as `serde_json::Value`s, what a UI
/// that never saw the Rust types can send:
///
/// ```json
/// {"command": "extend", "place": "Inbox", "tokens": [1, 2, 3]}
/// {"command": "set_tokens", "place": "Inbox", "tokens": []}
/// {"command": "remove", "place": "Inbox", "token": 4}
/// {"command": "replace", "place": "Inbox", "token": 4, "value": 9}
/// {"command": "add_amount", "place": "Water", "amount": 0.5}
/// {"command": "remove_amount", "place": "Water", "amount": 0.5}
/// {"command": "set_amount", "place": "Water", "amount": 2}
/// {"command": "switch_off", "transition": "Double"}
/// {"command": "set_param", "param": "season", "value": "Winter"}
/// {"command": "fire", "transition": "Double"}
/// {"command": "launch", "transition": "Ship", "value": 2}
/// {"command": "cancel", "firing": 7}
/// ```
///
/// Places and transitions travel by name, because a name is what an author, a
/// saved file or a config knows, and it survives a change in declaration
/// order; tokens and firings travel by id, because neither has a name and
/// the id is what the event log already gave the sender. A `launch` or a
/// `cancel` names the oldest reservation of a `transition` or a `firing`,
/// exactly one. `Command::from_json`
/// resolves the names and decodes the tokens against a net without changing
/// it, `Command::to_json` goes the other way, and `Net::apply_json` is the
/// two steps in one call. Both directions need the place to be marked
/// `NetBuilder::serializable`.
#[non_exhaustive]
pub enum Command {
    /// Append tokens to a place, in order: [`Net::extend`] erased.
    Extend {
        /// The place to append to.
        place: PlaceId,
        /// The tokens, each of which must be of the place's type. Either all
        /// of them are added or none is.
        tokens: Vec<Box<dyn Any + Send + Sync>>,
        /// The net the place's handle records ([`PlaceRef::net`]): it and its
        /// duplicates apply the command; `None` to judge the place by its index alone.
        net: Option<NetId>,
    },
    /// Replace everything in a place; an empty `tokens` clears it:
    /// [`Net::set_tokens`] erased.
    SetTokens {
        /// The place to overwrite.
        place: PlaceId,
        /// The new contents, each of which must be of the place's type. The
        /// old tokens are removed only once all of these have been checked.
        tokens: Vec<Box<dyn Any + Send + Sync>>,
        /// As for [`Extend`](Command::Extend).
        net: Option<NetId>,
    },
    /// Remove one token by id: [`Net::remove`].
    Remove {
        /// The place holding it.
        place: PlaceId,
        /// The token to remove. Its id retires with it.
        token: TokenId,
        /// As for [`Extend`](Command::Extend).
        net: Option<NetId>,
    },
    /// Overwrite one token in place, keeping its id: [`Net::replace`]
    /// erased.
    Replace {
        /// The place holding it.
        place: PlaceId,
        /// The token to overwrite.
        token: TokenId,
        /// Its new value, which must be of the place's type.
        value: Box<dyn Any + Send + Sync>,
        /// As for [`Extend`](Command::Extend).
        net: Option<NetId>,
    },
    /// Add an amount to a quantitative place: [`Net::add_amount`] erased.
    AddAmount {
        /// The quantitative place, or the place this net has for one that is
        /// a port of a subnet.
        place: PlaceId,
        /// The amount, of the place's type, or a whole number where the place
        /// holds an `f64` and one holds it exactly.
        amount: AnyAmount,
        /// As for [`Extend`](Command::Extend).
        net: Option<NetId>,
    },
    /// Remove an amount from a quantitative place: [`Net::remove_amount`]
    /// erased.
    RemoveAmount {
        /// The quantitative place, or the place this net has for one that is
        /// a port of a subnet.
        place: PlaceId,
        /// The amount, of the place's type, or a whole number where the place
        /// holds an `f64` and one holds it exactly.
        amount: AnyAmount,
        /// As for [`Extend`](Command::Extend).
        net: Option<NetId>,
    },
    /// Set the number of a quantitative place: [`Net::set_amount`] erased.
    SetAmount {
        /// The quantitative place, or the place this net has for one that is
        /// a port of a subnet.
        place: PlaceId,
        /// The amount, of the place's type, or a whole number where the place
        /// holds an `f64` and one holds it exactly.
        amount: AnyAmount,
        /// As for [`Extend`](Command::Extend).
        net: Option<NetId>,
    },
    /// Switch a transition on: [`Net::switch_on`].
    SwitchOn {
        /// The transition to switch on.
        transition: TransitionId,
    },
    /// Switch a transition off: [`Net::switch_off`].
    SwitchOff {
        /// The transition to switch off.
        transition: TransitionId,
    },
    /// Replace a parameter value: [`Net::set_param`] erased.
    ///
    /// The parameter is named, and the value must be of its type: a name
    /// this net has no parameter by is a
    /// [`NetError::NoSuchParam`](crate::NetError::NoSuchParam), and a value
    /// of another type a
    /// [`NetError::ParamTypeMismatch`](crate::NetError::ParamTypeMismatch)
    /// naming `"<erased>"` for the value's type, since an erased value
    /// cannot be asked for its type's name. With the `serde` feature a value
    /// a save does not keep is refused too
    /// ([`NetBuilder::param`](crate::NetBuilder::param)).
    SetParam {
        /// The parameter's name.
        param: String,
        /// The new value, of the parameter's type.
        value: Box<dyn Any + Send + Sync>,
    },
    /// Fire a transition: [`Net::fire_with`], its firing handed back at
    /// launch, or reserved for one that waits for its launch.
    Fire {
        /// The transition to fire.
        transition: TransitionId,
    },
    /// Launch a reserved firing with a value: [`Net::launch_with`].
    Launch {
        /// The oldest reservation of a transition, or a firing by its id.
        reserved: Reservation,
        /// What the transition function is handed as its
        /// [`launch_value`](crate::FiringInfo::launch_value).
        value: Value,
    },
    /// Cancel a reserved firing: [`Net::cancel`].
    Cancel {
        /// The oldest reservation of a transition, or a firing by its id.
        reserved: Reservation,
    },
}

impl Command {
    /// Appends tokens to a place, in iteration order.
    ///
    /// ```
    /// # use petritype::{Command, NetBuilder};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # b.port(inbox);
    /// # let mut net = b.build()?;
    /// net.apply(Command::extend(inbox, [1, 2, 3]))?;
    /// assert_eq!(net.count(inbox.id()), 3);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn extend<T: Send + Sync + 'static>(
        place: PlaceRef<T>,
        tokens: impl IntoIterator<Item = T>,
    ) -> Command {
        Command::Extend {
            place: place.id(),
            tokens: box_all(tokens),
            net: Some(place.net()),
        }
    }

    /// Appends one token to a place. Sugar for an [`extend`](Command::extend)
    /// of one, as [`Net::put`] is for [`Net::extend`].
    pub fn put<T: Send + Sync + 'static>(place: PlaceRef<T>, token: T) -> Command {
        Command::extend(place, [token])
    }

    /// Replaces everything in a place. An empty iterator clears it.
    pub fn set_tokens<T: Send + Sync + 'static>(
        place: PlaceRef<T>,
        tokens: impl IntoIterator<Item = T>,
    ) -> Command {
        Command::SetTokens {
            place: place.id(),
            tokens: box_all(tokens),
            net: Some(place.net()),
        }
    }

    /// Removes one token by id. The handle says which net the place is
    /// of; what it holds does not matter.
    pub fn remove<T>(place: PlaceRef<T>, token: TokenId) -> Command {
        Command::Remove {
            place: place.id(),
            token,
            net: Some(place.net()),
        }
    }

    /// Overwrites one token, keeping its id and its place in the queue.
    pub fn replace<T: Send + Sync + 'static>(
        place: PlaceRef<T>,
        token: TokenId,
        value: T,
    ) -> Command {
        Command::Replace {
            place: place.id(),
            token,
            value: Box::new(value),
            net: Some(place.net()),
        }
    }

    /// Adds an amount to a quantitative place.
    ///
    /// ```
    /// # use petritype::{Command, NetBuilder};
    /// # let mut b = NetBuilder::new();
    /// # let water = b.quantitative_place::<f64>("Water");
    /// # b.port(water);
    /// # let mut net = b.build()?;
    /// net.apply(Command::add_amount(water, 1.5))?;
    /// assert_eq!(net.level(water).amount, 1.5);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn add_amount<Q: Quantity>(place: QuantityRef<Q>, amount: Q) -> Command {
        Command::AddAmount {
            place: place.id(),
            amount: amount.any(),
            net: Some(place.net()),
        }
    }

    /// Removes an amount from a quantitative place.
    pub fn remove_amount<Q: Quantity>(place: QuantityRef<Q>, amount: Q) -> Command {
        Command::RemoveAmount {
            place: place.id(),
            amount: amount.any(),
            net: Some(place.net()),
        }
    }

    /// Sets the number of a quantitative place.
    pub fn set_amount<Q: Quantity>(place: QuantityRef<Q>, amount: Q) -> Command {
        Command::SetAmount {
            place: place.id(),
            amount: amount.any(),
            net: Some(place.net()),
        }
    }

    /// Switches a transition on.
    pub fn switch_on(transition: TransitionId) -> Command {
        Command::SwitchOn { transition }
    }

    /// Switches a transition off.
    pub fn switch_off(transition: TransitionId) -> Command {
        Command::SwitchOff { transition }
    }

    /// Replaces the value of the parameter named `name`:
    /// [`Net::set_param`] sent down a channel.
    ///
    /// ```
    /// # use petritype::{Command, NetBuilder};
    /// # let mut b = NetBuilder::new();
    /// b.param("scale", 2_u32);
    /// let mut net = b.build()?;
    ///
    /// net.apply(Command::set_param("scale", 10_u32))?;
    /// assert_eq!(net.param::<u32>("scale"), Some(&10));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// The bounds are a parameter's, not something the command needs: they
    /// are here so that a value that could never *be* a parameter is refused
    /// where it is written rather than where it lands.
    #[cfg(feature = "serde")]
    pub fn set_param<T>(name: impl Into<String>, value: T) -> Command
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Clone + Send + Sync + 'static,
    {
        Command::SetParam {
            param: name.into(),
            value: Box::new(value),
        }
    }

    /// Replaces the value of the parameter named `name`:
    /// [`Net::set_param`] sent down a channel. The `Clone` bound is the
    /// parameter's, so that a value that could never *be* one is refused
    /// where it is written.
    #[cfg(not(feature = "serde"))]
    pub fn set_param<T: Clone + Send + Sync + 'static>(
        name: impl Into<String>,
        value: T,
    ) -> Command {
        Command::SetParam {
            param: name.into(),
            value: Box::new(value),
        }
    }

    /// Fires a transition.
    pub fn fire(transition: TransitionId) -> Command {
        Command::Fire { transition }
    }

    /// Launches a reserved firing, the oldest reservation of a
    /// [`TransitionId`] or a [`FiringId`](crate::FiringId), with `value`.
    pub fn launch(reserved: impl Into<Reservation>, value: Value) -> Command {
        Command::Launch {
            reserved: reserved.into(),
            value,
        }
    }

    /// Cancels a reserved firing, the oldest reservation of a
    /// [`TransitionId`] or a [`FiringId`](crate::FiringId).
    pub fn cancel(reserved: impl Into<Reservation>) -> Command {
        Command::Cancel {
            reserved: reserved.into(),
        }
    }
}

impl fmt::Debug for Command {
    /// Prints the variant, its ids, and how many tokens a batch carries.
    ///
    /// An erased token has no `Debug` of its own: the formatter for it lives
    /// in the place it is destined for, which a `Command` does not have a
    /// handle on. The count is the part a reader of a log or a channel dump
    /// actually needs; [`Net::label`] renders a token once it has landed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Command::Extend { place, tokens, net } => f
                .debug_struct("Extend")
                .field("place", place)
                .field("tokens", &tokens.len())
                .field("net", net)
                .finish(),
            Command::SetTokens { place, tokens, net } => f
                .debug_struct("SetTokens")
                .field("place", place)
                .field("tokens", &tokens.len())
                .field("net", net)
                .finish(),
            Command::Remove { place, token, net } => f
                .debug_struct("Remove")
                .field("place", place)
                .field("token", token)
                .field("net", net)
                .finish(),
            Command::Replace {
                place, token, net, ..
            } => f
                .debug_struct("Replace")
                .field("place", place)
                .field("token", token)
                .field("net", net)
                .finish_non_exhaustive(),
            Command::AddAmount { place, amount, net } => f
                .debug_struct("AddAmount")
                .field("place", place)
                .field("amount", amount)
                .field("net", net)
                .finish(),
            Command::RemoveAmount { place, amount, net } => f
                .debug_struct("RemoveAmount")
                .field("place", place)
                .field("amount", amount)
                .field("net", net)
                .finish(),
            Command::SetAmount { place, amount, net } => f
                .debug_struct("SetAmount")
                .field("place", place)
                .field("amount", amount)
                .field("net", net)
                .finish(),
            Command::SwitchOn { transition } => f
                .debug_struct("SwitchOn")
                .field("transition", transition)
                .finish(),
            Command::SwitchOff { transition } => f
                .debug_struct("SwitchOff")
                .field("transition", transition)
                .finish(),
            // The name alone: an erased value cannot name its type
            // (DESIGN §10).
            Command::SetParam { param, .. } => f
                .debug_struct("SetParam")
                .field("param", param)
                .finish_non_exhaustive(),
            Command::Fire { transition } => f
                .debug_struct("Fire")
                .field("transition", transition)
                .finish(),
            Command::Launch { reserved, value } => f
                .debug_struct("Launch")
                .field("reserved", reserved)
                .field("value", value)
                .finish(),
            Command::Cancel { reserved } => f
                .debug_struct("Cancel")
                .field("reserved", reserved)
                .finish(),
        }
    }
}

impl Net {
    /// Carries out one erased [`Command`]: the far end of a channel from a UI
    /// thread, or of a decoder. [`apply_with`](Net::apply_with) with
    /// [`Launch::default()`].
    ///
    /// Each variant is the typed method of the same name with the type
    /// checked at run time instead of at compile time, and emits exactly what
    /// that method emits: an [`Added`](crate::Event::Added) per token for
    /// [`Extend`](Command::Extend), a [`Removed`](crate::Event::Removed) per
    /// old token and then an `Added` per new one for
    /// [`SetTokens`](Command::SetTokens), a `Removed` for
    /// [`Remove`](Command::Remove), a [`Mutated`](crate::Event::Mutated) for
    /// [`Replace`](Command::Replace), an
    /// [`AmountAdded`](crate::Event::AmountAdded), an
    /// [`AmountRemoved`](crate::Event::AmountRemoved) or both for a command of
    /// an amount, a
    /// [`Switched`](crate::Event::Switched) for a switch that actually
    /// moves, a [`ParamChanged`](crate::Event::ParamChanged) for a
    /// [`SetParam`](Command::SetParam), and what a firing, a launch or a
    /// cancel tells for [`Fire`](Command::Fire),
    /// [`Launch`](Command::Launch) and [`Cancel`](Command::Cancel).
    ///
    /// Returns the firing a `Fire`, a `Launch` or a `Cancel` made, as
    /// [`fire`](Net::fire), [`launch`](Net::launch) and
    /// [`cancel`](Net::cancel) hand it back, and `None` for any other.
    ///
    /// A token command, a switch and a `SetParam` notice nothing of the
    /// net's firings: one whose transition function has returned, or whose
    /// time is up, stays in flight until a call that launches, lands, waits
    /// or cancels. A `Fire`, a `Launch` and a `Cancel` first land what has
    /// returned and fail what is out of time, as their typed calls do.
    ///
    /// The program is outside the net: a token command is judged by the
    /// rule of [encapsulated nets](Net::is_encapsulated). A control's command
    /// is applied from inside ([`Net::press`]).
    ///
    /// # Errors
    ///
    /// [`CommandError::Net`], with the refusal of the typed method: for a
    /// token command, [`NoSuchPlace`](crate::NetError::NoSuchPlace) alone (a
    /// place of another net included), or else every reason that holds, the
    /// first leading and the others its
    /// [`also`](crate::NetError#the-reasons-of-a-refused-write), a
    /// [`TypeMismatch`](crate::NetError::TypeMismatch) for each token of
    /// another type before any other; for a switch,
    /// [`UnknownTransition`](crate::NetError::UnknownTransition); for a
    /// `SetParam`, [`NoSuchParam`](crate::NetError::NoSuchParam),
    /// [`ParamTypeMismatch`](crate::NetError::ParamTypeMismatch) or, with the
    /// `serde` feature, `ParamNotSerializable`; for a
    /// `Fire`, a `Launch` or a `Cancel`, what [`fire`](Net::fire),
    /// [`launch`](Net::launch) or [`cancel`](Net::cancel) refuses.
    /// **The net is untouched and silent in every case**: a batch is checked
    /// token by token before any of it is written, so a rejected command is
    /// one an observer never hears about.
    ///
    /// ```
    /// # use petritype::{Command, CommandError, NetBuilder, NetError};
    /// # use std::any::Any;
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # b.port(inbox);
    /// # let mut net = b.build()?;
    /// // A batch from an untyped sender, the second token of it wrong.
    /// let tokens: Vec<Box<dyn Any + Send + Sync>> = vec![Box::new(1_u32), Box::new("two")];
    /// let rejected = net.apply(Command::Extend { place: inbox.id(), tokens, net: None });
    ///
    /// assert!(matches!(rejected, Err(CommandError::Net(NetError::TypeMismatch { .. }))));
    /// assert_eq!(net.count(inbox.id()), 0, "not even the first token");
    /// assert_eq!(net.state_counter(), 0);
    /// assert_eq!(net.drain_events().count(), 0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn apply(&mut self, command: Command) -> Result<Option<Firing>, CommandError> {
        self.apply_with(command, Launch::default())
    }

    /// [`apply`](Net::apply), a [`Fire`](Command::Fire) or a
    /// [`Launch`](Command::Launch) judged against the thread limit
    /// `launch` states and, with `launch.wait`, waited for, as
    /// [`fire_with`](Net::fire_with) and [`launch_with`](Net::launch_with)
    /// do. Any other command minds no launch.
    ///
    /// # Errors
    ///
    /// As [`apply`](Net::apply)'s.
    pub fn apply_with(
        &mut self,
        command: Command,
        launch: Launch,
    ) -> Result<Option<Firing>, CommandError> {
        self.apply_erased(command, launch)
            .map_err(CommandError::Net)
    }

    /// [`apply_with`](Net::apply_with), refused with the net's own error:
    /// what a press applies a control's command by.
    pub(crate) fn apply_erased(
        &mut self,
        command: Command,
        launch: Launch,
    ) -> Result<Option<Firing>, NetError> {
        match command {
            Command::Extend { place, tokens, net } => {
                self.own_place(place, net)?;
                self.extend_erased(place, store_all(tokens), ERASED)?;
            }
            Command::SetTokens { place, tokens, net } => {
                self.own_place(place, net)?;
                self.set_erased(place, store_all(tokens), ERASED)?;
            }
            Command::Remove { place, token, net } => {
                self.own_place(place, net)?;
                self.check_holds_tokens(place, "a Remove at")?;
                self.remove(place, token)?;
            }
            Command::Replace {
                place,
                token,
                value,
                net,
            } => {
                self.own_place(place, net)?;
                self.replace_erased(place, token, ErasedToken::from(value), ERASED)?;
            }
            Command::AddAmount { place, amount, net } => {
                self.own_place(place, net)?;
                self.write_any_amount(place, AmountAct::Add, amount)?;
            }
            Command::RemoveAmount { place, amount, net } => {
                self.own_place(place, net)?;
                self.write_any_amount(place, AmountAct::Remove, amount)?;
            }
            Command::SetAmount { place, amount, net } => {
                self.own_place(place, net)?;
                self.write_any_amount(place, AmountAct::Set, amount)?;
            }
            Command::SwitchOn { transition } => self.set_switched_on(transition, true)?,
            Command::SwitchOff { transition } => self.set_switched_on(transition, false)?,
            Command::SetParam { param, value } => {
                self.set_param_erased(&param, ErasedToken::from(value), ERASED)?
            }
            Command::Fire { transition } => return self.fire_with(transition, launch),
            Command::Launch { reserved, value } => {
                return self.launch_with(reserved, value, launch).map(Some);
            }
            Command::Cancel { reserved } => return self.cancel(reserved).map(Some),
        }
        Ok(None)
    }

    /// [`NetError::NoSuchPlace`] for a command whose handle came from
    /// another net, what [`try_put`](Net::try_put) refuses a foreign
    /// handle with, or whose place this net does not have.
    fn own_place(&self, place: PlaceId, net: Option<NetId>) -> Result<(), NetError> {
        match net {
            Some(net) if !self.takes.has(net) => Err(NetError::NoSuchPlace { place }),
            _ if place.0 as usize >= self.places.len() => Err(NetError::NoSuchPlace { place }),
            _ => Ok(()),
        }
    }
}

/// One instruction in the form a wire, a file or an untyped UI can carry:
/// names instead of ids, and `serde_json::Value`s instead of tokens.
///
/// The shape is documented, and tested, under
/// [The JSON form](Command#the-json-form): an internally tagged object whose
/// `"command"` field is the variant in `snake_case`. It is ordinary data
/// (`Clone`, `PartialEq`, `Serialize`,
/// `Deserialize`) because nothing in it is erased yet;
/// [`Command::from_json`] is what turns it into the erased form a net can
/// apply, and the place it names must be marked
/// [`serializable`](crate::NetBuilder::serializable) for that to be possible.
#[cfg(feature = "serde")]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
#[non_exhaustive]
pub enum JsonCommand {
    /// Append tokens to a place: [`Command::Extend`].
    Extend {
        /// The place's name, as [`Net::place_named`] resolves it.
        place: String,
        /// The tokens, each parsed as the place's type.
        tokens: Vec<serde_json::Value>,
    },
    /// Replace everything in a place; `[]` clears it:
    /// [`Command::SetTokens`].
    SetTokens {
        /// The place's name.
        place: String,
        /// The new contents, each parsed as the place's type.
        tokens: Vec<serde_json::Value>,
    },
    /// Remove one token by id: [`Command::Remove`].
    Remove {
        /// The place's name.
        place: String,
        /// The token's id, a bare number, as the event log reported it.
        token: TokenId,
    },
    /// Overwrite one token, keeping its id: [`Command::Replace`].
    Replace {
        /// The place's name.
        place: String,
        /// The token's id.
        token: TokenId,
        /// Its new value, parsed as the place's type.
        value: serde_json::Value,
    },
    /// Add an amount to a quantitative place: [`Command::AddAmount`].
    AddAmount {
        /// The place's name.
        place: String,
        /// The amount, a JSON number, read as the place's type: one with a
        /// fraction or an exponent is no whole number, and a whole one serves
        /// for a real, as the `f64` nearest to it.
        amount: serde_json::Value,
    },
    /// Remove an amount from a quantitative place: [`Command::RemoveAmount`].
    RemoveAmount {
        /// The place's name.
        place: String,
        /// The amount, a JSON number, read as the place's type: one with a
        /// fraction or an exponent is no whole number, and a whole one serves
        /// for a real, as the `f64` nearest to it.
        amount: serde_json::Value,
    },
    /// Set the number of a quantitative place: [`Command::SetAmount`].
    SetAmount {
        /// The place's name.
        place: String,
        /// The amount, a JSON number, read as the place's type: one with a
        /// fraction or an exponent is no whole number, and a whole one serves
        /// for a real, as the `f64` nearest to it.
        amount: serde_json::Value,
    },
    /// Switch a transition on: [`Command::SwitchOn`].
    SwitchOn {
        /// The transition's name, as [`Net::transition_named`] resolves it.
        transition: String,
    },
    /// Switch a transition off: [`Command::SwitchOff`].
    SwitchOff {
        /// The transition's name.
        transition: String,
    },
    /// Replace a parameter value: [`Command::SetParam`].
    SetParam {
        /// The parameter's name.
        param: String,
        /// The new value, parsed as the parameter's type.
        value: serde_json::Value,
    },
    /// Fire a transition: [`Command::Fire`].
    Fire {
        /// The transition's name.
        transition: String,
    },
    /// Launch a reserved firing: [`Command::Launch`]. It names the oldest
    /// reservation of a `transition` or a `firing`, exactly one.
    Launch {
        /// The transition whose oldest reservation is launched.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition: Option<String>,
        /// The reserved firing, by its id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        firing: Option<FiringId>,
        /// The launch value: `null` or absent for none, a boolean, a number
        /// or a string.
        #[serde(default = "no_value", skip_serializing_if = "Value::is_none")]
        value: Value,
    },
    /// Cancel a reserved firing: [`Command::Cancel`], naming it as a
    /// [`Launch`](JsonCommand::Launch) does.
    Cancel {
        /// The transition whose oldest reservation is cancelled.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition: Option<String>,
        /// The reserved firing, by its id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        firing: Option<FiringId>,
    },
}

/// A launch value left out of a JSON `launch`: none.
#[cfg(feature = "serde")]
fn no_value() -> Value {
    Value::None
}

#[cfg(feature = "serde")]
impl Command {
    /// Resolves a [`JsonCommand`]'s names and decodes its tokens against
    /// `net`, producing the erased command [`apply`](Net::apply) takes,
    /// made for `net`.
    ///
    /// The net is read, never changed: this is the decode half of
    /// [`apply_json`](Net::apply_json), separate so that a caller can decode
    /// a file of commands once and apply them later, or report a bad one
    /// without having touched the net at all.
    ///
    /// # Errors
    ///
    /// [`CommandError::UnknownPlace`],
    /// [`CommandError::NoSuchTransitionName`] or
    /// [`CommandError::NoSuchParamName`] for a name the net does not have,
    /// [`CommandError::NotOneReservation`] for a `launch` or a `cancel`
    /// that names a transition and a firing, or neither,
    /// [`CommandError::NotSerializable`] for a place with no decoder
    /// recorded, and [`NetError::InvalidToken`] or
    /// [`CommandError::InvalidParam`] for a value that does not parse as the
    /// type it is meant for, with nothing half-decoded kept: the first token
    /// that fails, telling the others that do. What the net would refuse the
    /// command for is not told, since it is judged as it is applied.
    pub fn from_json(net: &Net, command: JsonCommand) -> Result<Command, CommandError> {
        Command::read(net, command).map_err(|unread| match unread {
            Unread::Tokens(tokens) => first_unread(tokens.refused),
            Unread::Amount(place, _, unfit) => net.unfit_amount(place, unfit).into(),
            Unread::Alone(refused) => refused,
        })
    }

    /// [`from_json`](Command::from_json), a write some token of which does
    /// not parse kept for the net to judge.
    fn read(net: &Net, command: JsonCommand) -> Result<Command, Unread> {
        let made_for = Some(net.family().0);
        match command {
            JsonCommand::Extend { place, tokens } => {
                let place = place_of_tokens(net, &place, "an Extend at")?;
                Ok(Command::Extend {
                    place,
                    tokens: decode_all(net, (place, ADD), tokens, Leaving::None)?,
                    net: made_for,
                })
            }
            JsonCommand::SetTokens { place, tokens } => {
                let place = place_of_tokens(net, &place, "a SetTokens at")?;
                Ok(Command::SetTokens {
                    place,
                    tokens: decode_all(net, (place, SET), tokens, Leaving::All)?,
                    net: made_for,
                })
            }
            JsonCommand::Remove { place, token } => Ok(Command::Remove {
                place: place_of_tokens(net, &place, "a Remove at")?,
                token,
                net: made_for,
            }),
            JsonCommand::Replace {
                place,
                token,
                value,
            } => {
                let place = place_of_tokens(net, &place, "a Replace at")?;
                let mut decoded =
                    decode_all(net, (place, REPLACE), vec![value], Leaving::One(token))?;
                Ok(Command::Replace {
                    place,
                    token,
                    value: decoded.pop().expect("one value in, one value out"),
                    net: made_for,
                })
            }
            JsonCommand::AddAmount { place, amount } => {
                let (place, amount) = amount_of(net, &place, AmountAct::Add, &amount)?;
                Ok(Command::AddAmount {
                    place,
                    amount,
                    net: made_for,
                })
            }
            JsonCommand::RemoveAmount { place, amount } => {
                let (place, amount) = amount_of(net, &place, AmountAct::Remove, &amount)?;
                Ok(Command::RemoveAmount {
                    place,
                    amount,
                    net: made_for,
                })
            }
            JsonCommand::SetAmount { place, amount } => {
                let (place, amount) = amount_of(net, &place, AmountAct::Set, &amount)?;
                Ok(Command::SetAmount {
                    place,
                    amount,
                    net: made_for,
                })
            }
            JsonCommand::SwitchOn { transition } => Ok(Command::SwitchOn {
                transition: transition_id(net, &transition)?,
            }),
            JsonCommand::SwitchOff { transition } => Ok(Command::SwitchOff {
                transition: transition_id(net, &transition)?,
            }),
            JsonCommand::SetParam { param, value } => {
                let slot = crate::param::param_slot(&net.params, &param).ok_or_else(|| {
                    CommandError::NoSuchParamName {
                        name: param.clone(),
                    }
                })?;
                let value =
                    (slot.form.from_json)(value).map_err(|source| CommandError::InvalidParam {
                        param: param.clone(),
                        expected: slot.type_name,
                        source,
                    })?;
                Ok(Command::SetParam { param, value })
            }
            JsonCommand::Fire { transition } => Ok(Command::Fire {
                transition: transition_id(net, &transition)?,
            }),
            JsonCommand::Launch {
                transition,
                firing,
                value,
            } => Ok(Command::Launch {
                reserved: reservation(net, "launch", transition, firing)?,
                value,
            }),
            JsonCommand::Cancel { transition, firing } => Ok(Command::Cancel {
                reserved: reservation(net, "cancel", transition, firing)?,
            }),
        }
    }

    /// This command in the form a wire carries, with the ids `net` gave it
    /// turned back into names and its tokens encoded by their places.
    ///
    /// The net is read, never changed. The inverse of
    /// [`from_json`](Command::from_json), for a caller that builds commands
    /// typed and sends them somewhere that has no types: a log, a replay
    /// file, a browser.
    ///
    /// # Errors
    ///
    /// [`CommandError::NotSerializable`] for a place with no encoder
    /// recorded; [`CommandError::Net`] wrapping
    /// [`NoSuchParam`](crate::NetError::NoSuchParam) or
    /// [`ParamTypeMismatch`](crate::NetError::ParamTypeMismatch) for a
    /// parameter this net does not have by that name or that type, and
    /// [`NoSuchPlace`](crate::NetError::NoSuchPlace) or
    /// [`UnknownTransition`](crate::NetError::UnknownTransition) for an id this
    /// net does not have, or a place made for another net. A token whose type is not the place's is
    /// [`TypeMismatch`](crate::NetError::TypeMismatch) rather than a `null`
    /// in the output: the place's encoder would quietly produce one, and a
    /// silently wrong wire message is worse than a rejected one. For the
    /// same reason, a token or a parameter value whose own `Serialize`
    /// refuses is [`CommandError::CannotEncodeToken`] or
    /// [`CommandError::CannotEncodeParam`], and a command at a window onto a
    /// subnet's port is [`CommandError::PortNotNamed`], since the port's name
    /// written as the place's would read back as another place, or as none.
    pub fn to_json(&self, net: &Net) -> Result<JsonCommand, CommandError> {
        match self {
            Command::Extend {
                place,
                tokens,
                net: made_for,
            } => Ok(JsonCommand::Extend {
                place: place_name(net, *place, *made_for, "an Extend at")?,
                tokens: encode_all(net, *place, tokens)?,
            }),
            Command::SetTokens {
                place,
                tokens,
                net: made_for,
            } => Ok(JsonCommand::SetTokens {
                place: place_name(net, *place, *made_for, "a SetTokens at")?,
                tokens: encode_all(net, *place, tokens)?,
            }),
            Command::Remove {
                place,
                token,
                net: made_for,
            } => Ok(JsonCommand::Remove {
                place: place_name(net, *place, *made_for, "a Remove at")?,
                token: *token,
            }),
            Command::Replace {
                place,
                token,
                value,
                net: made_for,
            } => Ok(JsonCommand::Replace {
                place: place_name(net, *place, *made_for, "a Replace at")?,
                token: *token,
                value: encode_all(net, *place, std::slice::from_ref(value))?
                    .pop()
                    .expect("one value in, one value out"),
            }),
            Command::AddAmount {
                place,
                amount,
                net: made_for,
            } => {
                let (place, amount) = amount_wire(net, *place, *made_for, AmountAct::Add, *amount)?;
                Ok(JsonCommand::AddAmount { place, amount })
            }
            Command::RemoveAmount {
                place,
                amount,
                net: made_for,
            } => {
                let (place, amount) =
                    amount_wire(net, *place, *made_for, AmountAct::Remove, *amount)?;
                Ok(JsonCommand::RemoveAmount { place, amount })
            }
            Command::SetAmount {
                place,
                amount,
                net: made_for,
            } => {
                let (place, amount) = amount_wire(net, *place, *made_for, AmountAct::Set, *amount)?;
                Ok(JsonCommand::SetAmount { place, amount })
            }
            Command::SwitchOn { transition } => Ok(JsonCommand::SwitchOn {
                transition: transition_name(net, *transition)?,
            }),
            Command::SwitchOff { transition } => Ok(JsonCommand::SwitchOff {
                transition: transition_name(net, *transition)?,
            }),
            Command::SetParam { param, value } => {
                let (param, to_json) = param_wire(net, param, &**value)?;
                match to_json(&**value) {
                    Ok(value) => Ok(JsonCommand::SetParam { param, value }),
                    Err(source) => Err(CommandError::CannotEncodeParam { param, source }),
                }
            }
            Command::Fire { transition } => Ok(JsonCommand::Fire {
                transition: transition_name(net, *transition)?,
            }),
            Command::Launch { reserved, value } => {
                let (transition, firing) = reservation_wire(net, *reserved)?;
                Ok(JsonCommand::Launch {
                    transition,
                    firing,
                    value: value.clone(),
                })
            }
            Command::Cancel { reserved } => {
                let (transition, firing) = reservation_wire(net, *reserved)?;
                Ok(JsonCommand::Cancel { transition, firing })
            }
        }
    }
}

#[cfg(feature = "serde")]
impl Net {
    /// [`Command::from_json`] and then [`apply`](Net::apply): one JSON
    /// instruction, carried out, and the firing a `fire`, a `launch` or a
    /// `cancel` made.
    ///
    /// Decoding happens first and in full, so a command rejected for a bad
    /// name or an unparsable token leaves the net exactly as `apply` would
    /// have: untouched and silent.
    ///
    /// # Errors
    ///
    /// Whatever [`Command::from_json`] or [`apply`](Net::apply) returns. An
    /// [`NetError::InvalidToken`] tells every other reason
    /// too, as every refused write does: each other token that does not
    /// parse, then what the net refuses the rest of the command for.
    ///
    /// ```
    /// use petritype::{CommandError, JsonCommand, NetBuilder, NetError};
    ///
    /// let mut b = NetBuilder::new();
    /// let shelf = b.place::<u32>("Shelf");
    /// b.port(shelf);
    /// b.capacity(shelf, 1);
    /// b.serializable(shelf);
    /// let mut net = b.build()?;
    ///
    /// let tokens = vec!["one".into(), 2.into()];
    /// let refused = net.apply_json(JsonCommand::Extend { place: "Shelf".into(), tokens });
    /// let Err(CommandError::Net(NetError::InvalidToken { also, .. })) = refused else { panic!("one") };
    /// assert!(matches!(also[..], [NetError::PlaceFull { adding: 2, .. }]));
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn apply_json(&mut self, command: JsonCommand) -> Result<Option<Firing>, CommandError> {
        match Command::read(self, command) {
            Ok(command) => self.apply(command),
            Err(Unread::Alone(refused)) => Err(refused),
            Err(Unread::Amount(place, act, unfit)) => {
                Err(self.refuse_unfit(place, act, unfit).into())
            }
            Err(Unread::Tokens(tokens)) => {
                let (_, others) = self.judge_outside(tokens.write, &tokens.given);
                let mut reasons = tokens.refused;
                reasons.extend(others);
                Err(first_unread(reasons))
            }
        }
    }
}

/// Why a JSON command could not be read for its net.
#[cfg(feature = "serde")]
enum Unread {
    /// Some token of a write does not parse.
    Tokens(Box<UnreadTokens>),
    /// What is given to a quantitative place by a write is no number of it.
    Amount(PlaceId, AmountAct, Unfit),
    /// Told alone: what is named does not exist, or cannot be read here.
    Alone(CommandError),
}

/// The first of `reasons`, a token that does not parse, telling the others.
#[cfg(feature = "serde")]
fn first_unread(reasons: Vec<NetError>) -> CommandError {
    NetError::first_of(reasons)
        .expect_err("a token that does not parse")
        .into()
}

/// A write some token of which does not parse, for the net to judge what
/// else it is refused for.
#[cfg(feature = "serde")]
struct UnreadTokens {
    /// An [`NetError::InvalidToken`] for each token that
    /// does not parse, in order, at least one.
    refused: Vec<NetError>,
    write: TokenWrite,
    /// The tokens that do.
    given: Vec<ErasedToken>,
}

#[cfg(feature = "serde")]
impl From<CommandError> for Unread {
    fn from(refused: CommandError) -> Unread {
        Unread::Alone(refused)
    }
}

/// The id of a named place, or [`CommandError::UnknownPlace`].
#[cfg(feature = "serde")]
fn named_place(net: &Net, name: &str) -> Result<PlaceId, CommandError> {
    net.place_named(name)
        .ok_or_else(|| CommandError::UnknownPlace {
            name: name.to_owned(),
        })
}

/// [`named_place`], one that holds tokens for the command `act`.
#[cfg(feature = "serde")]
fn place_of_tokens(net: &Net, name: &str, act: &'static str) -> Result<PlaceId, CommandError> {
    let place = named_place(net, name)?;
    net.check_holds_tokens(place, act)?;
    Ok(place)
}

/// The id of the quantitative place named `name`, and the amount `given` for
/// it by the write `act`, as a number of the place's type.
#[cfg(feature = "serde")]
fn amount_of(
    net: &Net,
    name: &str,
    act: AmountAct,
    given: &serde_json::Value,
) -> Result<(PlaceId, AnyAmount), Unread> {
    let place = named_place(net, name)?;
    let kind = net
        .check_quantitative(place, act.command_at())
        .map_err(CommandError::Net)?;
    match AnyAmount::of_kind(kind, given.into(), "the amount") {
        Ok(amount) => Ok((place, amount)),
        Err(why) => Err(Unread::Amount(place, act, Unfit { amount: None, why })),
    }
}

/// The name of the quantitative place `place`, and the `amount` the write
/// `act` gives it, as JSON has them.
#[cfg(feature = "serde")]
fn amount_wire(
    net: &Net,
    place: PlaceId,
    made_for: Option<NetId>,
    act: AmountAct,
    amount: AnyAmount,
) -> Result<(String, serde_json::Value), CommandError> {
    net.own_place(place, made_for)?;
    let kind = net.check_quantitative(place, act.command_at())?;
    let written = AnyAmount::of_kind(kind, amount.into(), "the amount").and_then(|amount| {
        let number = amount.json();
        number.ok_or_else(|| format!("the amount is {amount}: a real number is finite"))
    });
    let written = written.map_err(|why| {
        let amount = Some(amount);
        net.unfit_amount(place, Unfit { amount, why })
    })?;
    Ok((name_of(net, place)?, written.into()))
}

/// The id of a named transition, or [`CommandError::NoSuchTransitionName`].
#[cfg(feature = "serde")]
fn transition_id(net: &Net, name: &str) -> Result<TransitionId, CommandError> {
    net.transition_named(name)
        .ok_or_else(|| CommandError::NoSuchTransitionName {
            name: name.to_owned(),
        })
}

/// The reservation a JSON `command`, a launch or a cancel, names by exactly
/// one of a transition and a firing.
#[cfg(feature = "serde")]
fn reservation(
    net: &Net,
    command: &'static str,
    transition: Option<String>,
    firing: Option<FiringId>,
) -> Result<Reservation, CommandError> {
    match (transition, firing) {
        (Some(transition), None) => Ok(Reservation::Oldest(transition_id(net, &transition)?)),
        (None, Some(firing)) => Ok(Reservation::Firing(firing)),
        _ => Err(CommandError::NotOneReservation { command }),
    }
}

/// A reservation as a JSON command names it: the transition's name, or the
/// firing's id.
#[cfg(feature = "serde")]
fn reservation_wire(
    net: &Net,
    reserved: Reservation,
) -> Result<(Option<String>, Option<FiringId>), CommandError> {
    Ok(match reserved {
        Reservation::Oldest(transition) => (Some(transition_name(net, transition)?), None),
        Reservation::Firing(firing) => (None, Some(firing)),
    })
}

/// The name and encoder of the parameter `name`, which this value is for:
/// [`CommandError::Net`] wrapping a
/// [`NoSuchParam`](crate::NetError::NoSuchParam) for a name the net has no
/// parameter by, or a [`ParamTypeMismatch`](crate::NetError::ParamTypeMismatch)
/// for a value of another type.
#[cfg(feature = "serde")]
fn param_wire(
    net: &Net,
    name: &str,
    value: &(dyn Any + Send + Sync),
) -> Result<(String, crate::place::ToJsonFn), CommandError> {
    let Some(slot) = crate::param::param_slot(&net.params, name) else {
        return Err(NetError::NoSuchParam {
            name: name.to_owned(),
        }
        .into());
    };
    if value.type_id() != slot.type_id {
        return Err(NetError::ParamTypeMismatch {
            name: name.to_owned(),
            expected: slot.type_name,
            found: ERASED,
        }
        .into());
    }
    Ok((name.to_owned(), slot.form.to_json))
}

/// The name of a place, [`NetError::NoSuchPlace`](crate::NetError::NoSuchPlace)
/// for one this net does not have or of a command made for another net,
/// or [`CommandError::PortNotNamed`] for a window, which a name alone does
/// not name.
#[cfg(feature = "serde")]
fn place_name(
    net: &Net,
    place: PlaceId,
    made_for: Option<NetId>,
    act: &'static str,
) -> Result<String, CommandError> {
    net.own_place(place, made_for)?;
    net.check_holds_tokens(place, act)?;
    name_of(net, place)
}

/// The name of `place`, one of the net's, [`CommandError::PortNotNamed`] for
/// a window.
#[cfg(feature = "serde")]
fn name_of(net: &Net, place: PlaceId) -> Result<String, CommandError> {
    let slot = &net.places[place.0 as usize];
    match slot.meta.window {
        None => Ok(slot.meta.name.clone()),
        Some(window) => Err(CommandError::PortNotNamed {
            place,
            subnet: net.places[window.subnet.0 as usize].meta.name.clone(),
            port: slot.meta.name.clone(),
        }),
    }
}

/// The name of a transition, or
/// [`NetError::UnknownTransition`](crate::NetError::UnknownTransition).
#[cfg(feature = "serde")]
fn transition_name(net: &Net, transition: TransitionId) -> Result<String, CommandError> {
    if !net.knows(transition) {
        return Err(CommandError::Net(crate::NetError::UnknownTransition {
            transition,
        }));
    }
    Ok(net.transitions[transition.0 as usize].name.clone())
}

/// Parses the values a write `act` at `place` gives as the place's type,
/// with the place's recorded `from_json`, the write taking `leaving` out:
/// every token, or, where any does not parse, the write as [`Unread`] keeps
/// it.
///
/// `place` has already been resolved from a name, so it indexes this net.
/// The net's [`Templates`](crate::Templates) are in scope while the values
/// are parsed, so a token that carries a [`Net`] of its own (a vehicle and
/// its cabin) is rebuilt from the registry of the net it is going into.
#[cfg(feature = "serde")]
fn decode_all(
    net: &Net,
    (place, act): (PlaceId, &'static str),
    values: Vec<serde_json::Value>,
    leaving: Leaving,
) -> Result<Vec<Box<dyn Any + Send + Sync>>, Unread> {
    let slot = &net.places[place.0 as usize];
    let from_json = slot
        .meta
        .from_json
        .ok_or_else(|| CommandError::NotSerializable {
            place,
            name: slot.meta.name.clone(),
        })?;
    let (mut tokens, mut refused) = (Vec::with_capacity(values.len()), Vec::new());
    net.templates.scope(|| {
        for value in values {
            match from_json(value) {
                Ok(token) => tokens.push(token),
                Err(source) => refused.push(NetError::InvalidToken {
                    place,
                    name: slot.meta.name.clone(),
                    expected: slot.meta.type_name,
                    source,
                    also: Box::default(),
                }),
            }
        }
    });
    if refused.is_empty() {
        return Ok(tokens);
    }
    let write = TokenWrite {
        place,
        act,
        found: ERASED,
        unread: refused.len(),
        leaving,
    };
    Err(Unread::Tokens(Box::new(UnreadTokens {
        refused,
        write,
        given: store_all(tokens),
    })))
}

/// Renders a batch of erased tokens as the place's type would, with the
/// place's recorded `to_json`.
///
/// The [`TypeId`](std::any::TypeId) check is this function's own: `to_json`
/// answers a failed downcast with `Null`, which on a wire is indistinguishable
/// from a token that really is null.
#[cfg(feature = "serde")]
fn encode_all(
    net: &Net,
    place: PlaceId,
    tokens: &[Box<dyn Any + Send + Sync>],
) -> Result<Vec<serde_json::Value>, CommandError> {
    let slot = net
        .places
        .get(place.0 as usize)
        .ok_or(crate::NetError::NoSuchPlace { place })?;
    let to_json = slot
        .meta
        .to_json
        .ok_or_else(|| CommandError::NotSerializable {
            place,
            name: slot.meta.name.clone(),
        })?;
    tokens
        .iter()
        .map(|token| {
            if (**token).type_id() == slot.meta.type_id {
                to_json(&**token).map_err(|source| CommandError::CannotEncodeToken {
                    place,
                    name: slot.meta.name.clone(),
                    source,
                })
            } else {
                Err(CommandError::from(crate::NetError::TypeMismatch {
                    place,
                    name: slot.meta.name.clone(),
                    expected: slot.meta.type_name,
                    found: ERASED,
                    also: Box::default(),
                }))
            }
        })
        .collect()
}
