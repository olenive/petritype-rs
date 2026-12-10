//! External input with the types forgotten: [`Command`] and [`Net::apply`].
//!
//! The module is private and everything public in it is re-exported from the
//! crate root, so the narrative lives on [`Command`] itself rather than here.

use std::any::Any;
use std::fmt;

use crate::encapsulated::{ADD, REPLACE, SET};
use crate::error::CommandError;
#[cfg(feature = "serde")]
use crate::error::NetError;
use crate::ids::{PlaceId, PlaceRef, TokenId, TransitionId};
use crate::net::Net;
use crate::place::{ErasedToken, box_all, store_all};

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
/// crosses a thread, or comes from a source that never knew the types.
///
/// In-process code does not need this. A caller holding `&mut Net` and a
/// [`PlaceRef<T>`] has [`Net::put`], [`Net::extend`], [`Net::set_tokens`],
/// [`Net::remove`] and [`Net::replace`], all of which are checked when they
/// compile. `Command` is for the input that *cannot* be: a value sent down a
/// channel from a UI thread, a line read from a file, a message from a
/// scripting layer. Such a sender has no `&mut Net` to call a method on, and
/// often no `T` either, so the instruction has to become data first and be
/// carried out later, by whoever does hold the net.
///
/// Being data is the whole of it. A `Command` owns its tokens as
/// `Box<dyn Any + Send + Sync>`, so it is `Send + Sync` and crosses a thread
/// boundary; [`Net::apply`] is where the type comes back, by comparing each
/// token's [`TypeId`](std::any::TypeId) with the one its place recorded: a
/// check the typed calls, such as [`Net::put`], make when they compile.
///
/// It is not `Clone` and not `PartialEq`: an erased token can be neither
/// cloned nor compared without the vtable its place holds. Its `Debug` prints
/// how *many* tokens a batch has rather than what they are, for the same
/// reason.
///
/// The enum is `#[non_exhaustive]`: match with a `_` arm.
///
/// # Typed on the way out, erased on the wire
///
/// The constructors ([`put`](Command::put), [`extend`](Command::extend),
/// [`set_tokens`](Command::set_tokens), [`replace`](Command::replace)) take
/// a `PlaceRef<T>` and `T`s, so an author on the sending side still gets the
/// compile error for putting a `String` in a place of `u32`. Only the value
/// that travels is erased. The variants are public too, for a sender that
/// genuinely has no type to offer (a script, or a decoder) and pays the
/// runtime check instead.
///
/// A `Command` carries a [`PlaceId`], never the [`NetId`](crate::NetId) stamp
/// a `PlaceRef` has. The stamp is process-local and means nothing at the far
/// end of a channel or a file, so carrying it would be a promise the wire
/// cannot keep; the `TypeId` check in `apply` is what protects the net
/// instead. The consequence is worth stating plainly: a command built for one
/// net and applied to another lands on whatever place has that index there,
/// and succeeds if the types happen to agree. Send commands to the net they
/// were made for.
///
/// # Atomic
///
/// A rejected command changes nothing and emits nothing. An
/// [`Extend`](Command::Extend) whose third token is of the wrong type adds
/// none of the three, and a [`SetTokens`](Command::SetTokens) that is
/// rejected does not clear the place on its way out: every token is checked
/// before any of them is written.
///
/// An accepted command is otherwise exactly the typed method of the same
/// name, down to the events: the typed methods and `apply` share one erased
/// insertion path, so the two cannot drift.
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
/// // The switch travels the same way.
/// net.apply(Command::switch_off(double))?;
/// assert!(!net.is_switched_on(double));
/// assert_eq!(net.fire(None)?, None, "switched off");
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
/// {"command": "switch_off", "transition": "Double"}
/// {"command": "set_param", "param": "api_token", "value": "s3cret"}
/// ```
///
/// Places and transitions travel by name, because a name is what an author, a
/// saved file or a config knows, and it survives a change in declaration
/// order; tokens travel by [`TokenId`], because a token has no name and the
/// id is what the event log already gave the sender. `Command::from_json`
/// resolves the names and decodes the tokens against a net without changing
/// it, `Command::to_json` goes the other way, and `Net::apply_json` is the
/// two steps in one call. Both directions need the place to be marked
/// `NetBuilder::serializable` or, for a parameter,
/// `NetBuilder::serializable_param`.
#[non_exhaustive]
pub enum Command {
    /// Append tokens to a place, in order: [`Net::extend`] erased.
    Extend {
        /// The place to append to.
        place: PlaceId,
        /// The tokens, each of which must be of the place's type. Either all
        /// of them are added or none is.
        tokens: Vec<Box<dyn Any + Send + Sync>>,
    },
    /// Replace everything in a place; an empty `tokens` clears it:
    /// [`Net::set_tokens`] erased.
    SetTokens {
        /// The place to overwrite.
        place: PlaceId,
        /// The new contents, each of which must be of the place's type. The
        /// old tokens are removed only once all of these have been checked.
        tokens: Vec<Box<dyn Any + Send + Sync>>,
    },
    /// Remove one token by id: [`Net::remove`].
    Remove {
        /// The place holding it.
        place: PlaceId,
        /// The token to remove. Its id retires with it.
        token: TokenId,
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
    /// cannot be asked for its type's name.
    SetParam {
        /// The parameter's name.
        name: String,
        /// The new value, of the parameter's type.
        value: Box<dyn Any + Send + Sync>,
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
        }
    }

    /// Removes one token by id.
    ///
    /// The only constructor that takes a [`PlaceId`] rather than a
    /// `PlaceRef<T>`, because removal does not care what the place holds,
    /// exactly as [`Net::remove`] does not.
    pub fn remove(place: PlaceId, token: TokenId) -> Command {
        Command::Remove { place, token }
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
    /// #[derive(Clone, PartialEq, Debug)]
    /// struct Scale(u32);
    ///
    /// # let mut b = NetBuilder::new();
    /// b.param("scale", Scale(2));
    /// let mut net = b.build()?;
    ///
    /// net.apply(Command::set_param("scale", Scale(10)))?;
    /// assert_eq!(net.param::<Scale>("scale"), Some(&Scale(10)));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// The `Clone` bound is the parameter bound, not something the command
    /// needs: it is here so that a value that could never *be* a parameter is
    /// refused where it is written rather than where it lands.
    pub fn set_param<T: Clone + Send + Sync + 'static>(
        name: impl Into<String>,
        value: T,
    ) -> Command {
        Command::SetParam {
            name: name.into(),
            value: Box::new(value),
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
            Command::Extend { place, tokens } => f
                .debug_struct("Extend")
                .field("place", place)
                .field("tokens", &tokens.len())
                .finish(),
            Command::SetTokens { place, tokens } => f
                .debug_struct("SetTokens")
                .field("place", place)
                .field("tokens", &tokens.len())
                .finish(),
            Command::Remove { place, token } => f
                .debug_struct("Remove")
                .field("place", place)
                .field("token", token)
                .finish(),
            Command::Replace { place, token, .. } => f
                .debug_struct("Replace")
                .field("place", place)
                .field("token", token)
                .finish_non_exhaustive(),
            Command::SwitchOn { transition } => f
                .debug_struct("SwitchOn")
                .field("transition", transition)
                .finish(),
            Command::SwitchOff { transition } => f
                .debug_struct("SwitchOff")
                .field("transition", transition)
                .finish(),
            // The name alone: a parameter may be a secret, and an erased
            // value cannot name its type anyway (DESIGN §10).
            Command::SetParam { name, .. } => f
                .debug_struct("SetParam")
                .field("name", name)
                .finish_non_exhaustive(),
        }
    }
}

impl Net {
    /// Carries out one erased [`Command`]: the far end of a channel from a UI
    /// thread, or of a decoder.
    ///
    /// Each variant is the typed method of the same name with the type
    /// checked at run time instead of at compile time, and emits exactly what
    /// that method emits: an [`Added`](crate::Event::Added) per token for
    /// [`Extend`](Command::Extend), a [`Removed`](crate::Event::Removed) per
    /// old token and then an `Added` per new one for
    /// [`SetTokens`](Command::SetTokens), a `Removed` for
    /// [`Remove`](Command::Remove), a [`Mutated`](crate::Event::Mutated) for
    /// [`Replace`](Command::Replace), and a
    /// [`Switched`](crate::Event::Switched) for an
    /// [`SwitchOn`](Command::SwitchOn) or [`SwitchOff`](Command::SwitchOff) that
    /// actually moves the switch, and a
    /// [`ParamChanged`](crate::Event::ParamChanged) for a
    /// [`SetParam`](Command::SetParam).
    /// [`state_counter`](Net::state_counter)
    /// therefore moves by the number of events, and by nothing else: `apply`
    /// has no tick of its own.
    ///
    /// Commands may be applied whenever the caller holds `&mut Net`,
    /// including while firings are in flight.
    ///
    /// # Errors
    ///
    /// [`CommandError::Net`], wrapping
    /// [`NoSuchPlace`](crate::NetError::NoSuchPlace),
    /// [`UnknownTransition`](crate::NetError::UnknownTransition),
    /// [`NoSuchToken`](crate::NetError::NoSuchToken),
    /// [`TypeMismatch`](crate::NetError::TypeMismatch) or, for a
    /// [`SetParam`](Command::SetParam) of a name this net has no parameter
    /// by, [`NoSuchParam`](crate::NetError::NoSuchParam), and of a value of
    /// another type, [`ParamTypeMismatch`](crate::NetError::ParamTypeMismatch);
    /// a token command
    /// the rule of [encapsulated nets](Net::is_encapsulated) refuses is
    /// [`EncapsulatedNet`](crate::NetError::EncapsulatedNet), asked after the place and
    /// the tokens' type.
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
    /// let rejected = net.apply(Command::Extend { place: inbox.id(), tokens });
    ///
    /// assert!(matches!(rejected, Err(CommandError::Net(NetError::TypeMismatch { .. }))));
    /// assert_eq!(net.count(inbox.id()), 0, "not even the first token");
    /// assert_eq!(net.state_counter(), 0);
    /// assert_eq!(net.drain_events().count(), 0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn apply(&mut self, command: Command) -> Result<(), CommandError> {
        self.sweep_firings();
        match command {
            // The place and the tokens' type first, then the rule of
            // encapsulated nets, as the runner answers them (`unknown_place`,
            // `invalid_token`, then `encapsulated_net`).
            Command::Extend { place, tokens } => {
                let tokens = store_all(tokens);
                self.check_tokens(place, &tokens, ERASED)?;
                self.admit(place, ADD)?;
                self.extend_erased(place, tokens, ERASED)?;
            }
            Command::SetTokens { place, tokens } => {
                let tokens = store_all(tokens);
                self.check_tokens(place, &tokens, ERASED)?;
                self.admit(place, SET)?;
                self.set_erased(place, tokens, ERASED)?;
            }
            Command::Remove { place, token } => self.remove(place, token)?,
            Command::Replace {
                place,
                token,
                value,
            } => {
                let value = ErasedToken::from(value);
                self.check_tokens(place, std::slice::from_ref(&value), ERASED)?;
                self.admit(place, REPLACE)?;
                self.replace_erased(place, token, value, ERASED)?;
            }
            Command::SwitchOn { transition } => self.set_switched_on(transition, true)?,
            Command::SwitchOff { transition } => self.set_switched_on(transition, false)?,
            Command::SetParam { name, value } => {
                self.set_param_erased(&name, ErasedToken::from(value), ERASED)?
            }
        }
        Ok(())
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
        /// The parameter's name, given with
        /// [`serializable_param`](crate::NetBuilder::serializable_param).
        param: String,
        /// The new value, parsed as the parameter's type.
        value: serde_json::Value,
    },
}

#[cfg(feature = "serde")]
impl Command {
    /// Resolves a [`JsonCommand`]'s names and decodes its tokens against
    /// `net`, producing the erased command [`apply`](Net::apply) takes.
    ///
    /// The net is read, never changed: this is the decode half of
    /// [`apply_json`](Net::apply_json), separate so that a caller can decode
    /// a file of commands once and apply them later, or report a bad one
    /// without having touched the net at all.
    ///
    /// # Errors
    ///
    /// [`CommandError::NoSuchPlaceName`],
    /// [`CommandError::NoSuchTransitionName`] or
    /// [`CommandError::NoSuchParamName`] for a name the net does not have,
    /// [`CommandError::NotSerializable`] for a place with no decoder
    /// recorded, and [`CommandError::InvalidToken`] or
    /// [`CommandError::InvalidParam`] for a value that does not parse as the
    /// type it is meant for: the first one that fails, with nothing
    /// half-decoded kept.
    pub fn from_json(net: &Net, command: JsonCommand) -> Result<Command, CommandError> {
        match command {
            JsonCommand::Extend { place, tokens } => {
                let place = place_id(net, &place)?;
                Ok(Command::Extend {
                    place,
                    tokens: decode_all(net, place, tokens)?,
                })
            }
            JsonCommand::SetTokens { place, tokens } => {
                let place = place_id(net, &place)?;
                Ok(Command::SetTokens {
                    place,
                    tokens: decode_all(net, place, tokens)?,
                })
            }
            JsonCommand::Remove { place, token } => Ok(Command::Remove {
                place: place_id(net, &place)?,
                token,
            }),
            JsonCommand::Replace {
                place,
                token,
                value,
            } => {
                let place = place_id(net, &place)?;
                let mut decoded = decode_all(net, place, vec![value])?;
                Ok(Command::Replace {
                    place,
                    token,
                    value: decoded.pop().expect("one value in, one value out"),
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
                let Some(from_json) = slot.from_json else {
                    return Err(CommandError::ParamNotSerializable { name: param });
                };
                let value = from_json(value).map_err(|source| CommandError::InvalidParam {
                    param: param.clone(),
                    expected: slot.type_name,
                    source,
                })?;
                Ok(Command::SetParam { name: param, value })
            }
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
    /// recorded, [`CommandError::ParamNotSerializable`] for a
    /// [`SetParam`](Command::SetParam) of a parameter not given with
    /// `serializable_param`; [`CommandError::Net`] wrapping
    /// [`NoSuchParam`](crate::NetError::NoSuchParam) or
    /// [`ParamTypeMismatch`](crate::NetError::ParamTypeMismatch) for a
    /// parameter this net does not have by that name or that type, and
    /// [`NoSuchPlace`](crate::NetError::NoSuchPlace) or
    /// [`UnknownTransition`](crate::NetError::UnknownTransition) for an id this
    /// net does not have, which is what a command built for another net
    /// usually looks like from here. A token whose type is not the place's is
    /// [`TypeMismatch`](crate::NetError::TypeMismatch) rather than a `null`
    /// in the output: the place's encoder would quietly produce one, and a
    /// silently wrong wire message is worse than a rejected one. For the
    /// same reason, since 2026-11-28, a token or a parameter value whose own
    /// `Serialize` refuses is [`CommandError::CannotEncodeToken`] or
    /// [`CommandError::CannotEncodeParam`], where the error's text was
    /// written in its place, and a command at a window onto a subnet's port
    /// is [`CommandError::PortNotNamed`], where the port's name was written
    /// as the place's and read back as another place, or as none.
    pub fn to_json(&self, net: &Net) -> Result<JsonCommand, CommandError> {
        match self {
            Command::Extend { place, tokens } => Ok(JsonCommand::Extend {
                place: place_name(net, *place)?,
                tokens: encode_all(net, *place, tokens)?,
            }),
            Command::SetTokens { place, tokens } => Ok(JsonCommand::SetTokens {
                place: place_name(net, *place)?,
                tokens: encode_all(net, *place, tokens)?,
            }),
            Command::Remove { place, token } => Ok(JsonCommand::Remove {
                place: place_name(net, *place)?,
                token: *token,
            }),
            Command::Replace {
                place,
                token,
                value,
            } => Ok(JsonCommand::Replace {
                place: place_name(net, *place)?,
                token: *token,
                value: encode_all(net, *place, std::slice::from_ref(value))?
                    .pop()
                    .expect("one value in, one value out"),
            }),
            Command::SwitchOn { transition } => Ok(JsonCommand::SwitchOn {
                transition: transition_name(net, *transition)?,
            }),
            Command::SwitchOff { transition } => Ok(JsonCommand::SwitchOff {
                transition: transition_name(net, *transition)?,
            }),
            Command::SetParam { name, value } => {
                let (param, to_json) = param_wire(net, name, &**value)?;
                match to_json(&**value) {
                    Ok(value) => Ok(JsonCommand::SetParam { param, value }),
                    Err(source) => Err(CommandError::CannotEncodeParam { param, source }),
                }
            }
        }
    }
}

#[cfg(feature = "serde")]
impl Net {
    /// [`Command::from_json`] and then [`apply`](Net::apply): one JSON
    /// instruction, carried out.
    ///
    /// Decoding happens first and in full, so a command rejected for a bad
    /// name or an unparsable token leaves the net exactly as `apply` would
    /// have: untouched and silent.
    ///
    /// # Errors
    ///
    /// Whatever [`Command::from_json`] or [`apply`](Net::apply) returns.
    pub fn apply_json(&mut self, command: JsonCommand) -> Result<(), CommandError> {
        let command = Command::from_json(self, command)?;
        self.apply(command)
    }
}

/// The id of a named place, or [`CommandError::NoSuchPlaceName`].
#[cfg(feature = "serde")]
fn place_id(net: &Net, name: &str) -> Result<PlaceId, CommandError> {
    net.place_named(name)
        .ok_or_else(|| CommandError::NoSuchPlaceName {
            name: name.to_owned(),
        })
}

/// The id of a named transition, or [`CommandError::NoSuchTransitionName`].
#[cfg(feature = "serde")]
fn transition_id(net: &Net, name: &str) -> Result<TransitionId, CommandError> {
    net.transition_named(name)
        .ok_or_else(|| CommandError::NoSuchTransitionName {
            name: name.to_owned(),
        })
}

/// The name and encoder of the parameter `name`, which this value is for:
/// [`CommandError::Net`] wrapping a
/// [`NoSuchParam`](crate::NetError::NoSuchParam) for a name the net has no
/// parameter by, or a [`ParamTypeMismatch`](crate::NetError::ParamTypeMismatch)
/// for a value of another type, and [`CommandError::ParamNotSerializable`]
/// for a parameter not given with
/// [`serializable_param`](crate::NetBuilder::serializable_param).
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
    match slot.to_json {
        Some(to_json) => Ok((name.to_owned(), to_json)),
        None => Err(CommandError::ParamNotSerializable {
            name: name.to_owned(),
        }),
    }
}

/// The name of a place, [`NetError::NoSuchPlace`](crate::NetError::NoSuchPlace),
/// or [`CommandError::PortNotNamed`] for a window, which a name alone does
/// not name.
#[cfg(feature = "serde")]
fn place_name(net: &Net, place: PlaceId) -> Result<String, CommandError> {
    let slot = net
        .places
        .get(place.0 as usize)
        .ok_or(CommandError::Net(crate::NetError::NoSuchPlace { place }))?;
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
    net.transitions
        .get(transition.0 as usize)
        .map(|slot| slot.name.clone())
        .ok_or_else(|| CommandError::Net(crate::NetError::UnknownTransition { transition }))
}

/// Parses a batch of wire values as the place's type, with the place's
/// recorded `from_json`.
///
/// `place` has already been resolved from a name, so it indexes this net.
/// The net's [`Templates`](crate::Templates) are in scope while the values
/// are parsed, so a token that carries a [`Net`] of its own (a vehicle and
/// its cabin) is rebuilt from the registry of the net it is going into.
#[cfg(feature = "serde")]
fn decode_all(
    net: &Net,
    place: PlaceId,
    values: Vec<serde_json::Value>,
) -> Result<Vec<Box<dyn Any + Send + Sync>>, CommandError> {
    let slot = &net.places[place.0 as usize];
    let from_json = slot
        .meta
        .from_json
        .ok_or_else(|| CommandError::NotSerializable {
            place,
            name: slot.meta.name.clone(),
        })?;
    net.templates.scope(|| {
        values
            .into_iter()
            .map(|value| {
                from_json(value).map_err(|source| CommandError::InvalidToken {
                    place,
                    name: slot.meta.name.clone(),
                    expected: slot.meta.type_name,
                    source,
                })
            })
            .collect()
    })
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
                }))
            }
        })
        .collect()
}
