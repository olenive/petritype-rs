//! The core's errors mapped onto the protocol's closed set of codes
//! (DESIGN §19.3.7): one function, a test per arm; and the message of a
//! refusal of the rule of encapsulated nets, with each net named as the wire
//! names it.

use std::fmt;

use petritype::{BuildError, CommandError, EncapsulatedRefusal, Net, NetError, NetId, PressError};

use crate::protocol::ErrorCode;
use crate::registry::LoadError;
use crate::translate::FilterError;

/// An error from the core or a factory, borrowed, for [`code_of`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum CoreError<'a> {
    /// From `apply_json` and friends.
    Command(&'a CommandError),
    /// From the net's own methods.
    Net(&'a NetError),
    /// From a factory.
    Load(&'a LoadError),
    /// From reading a request's filter (PROTOCOL.md §13.2).
    Filter(&'a FilterError),
    /// From pressing a control (PROTOCOL.md §6).
    Press(&'a PressError),
}

/// The protocol code for a core or factory error. The message sent with it is
/// the error's `Display`, but for a refusal of the rule of encapsulated nets
/// ([`encapsulated_message`]).
pub(crate) fn code_of(error: CoreError<'_>) -> ErrorCode {
    match error {
        CoreError::Command(error) => match error {
            CommandError::Net(error) => code_of(CoreError::Net(error)),
            CommandError::NoSuchPlaceName { .. } => ErrorCode::UnknownPlace,
            CommandError::NoSuchTransitionName { .. } => ErrorCode::UnknownTransition,
            CommandError::NotSerializable { .. } => ErrorCode::NotSerializable,
            // Also a nested token whose saved net the core refuses
            // (PROTOCOL.md §12.5): an unknown template, a parameter the
            // template does not declare, an unknown inner place, an inner
            // token that does not decode. The core reports each through the
            // token's `Deserialize`, so each is the token that did not
            // decode.
            CommandError::InvalidToken { .. } => ErrorCode::InvalidToken,
            // A name no parameter of the net goes by: the runtime can set
            // parameters (§6.4), the request named one that is not there.
            // The shared transcript `05_nested_nets.json` pins it.
            CommandError::NoSuchParamName { .. } => ErrorCode::InvalidParams,
            // A parameter not given with `serializable_param` cannot cross
            // the wire at all: this runtime cannot do it.
            CommandError::ParamNotSerializable { .. } => ErrorCode::Unsupported,
            // The value is a request parameter that did not decode, not a
            // token: `invalid_params`.
            CommandError::InvalidParam { .. } => ErrorCode::InvalidParams,
            // A launch or a cancel naming both a transition and a firing,
            // or neither, as the `launch` request answers it (§6.3).
            CommandError::NotOneReservation { .. } => ErrorCode::InvalidParams,
            _ => ErrorCode::Internal,
        },
        CoreError::Net(error) => match error {
            // Also a filter whose `places` names a place the net does not
            // have, from `Net::query` and `Net::query_ids` (PROTOCOL.md
            // §13.2).
            NetError::NoSuchPlace { .. } => ErrorCode::UnknownPlace,
            NetError::UnknownTransition { .. } => ErrorCode::UnknownTransition,
            NetError::NoSuchToken { .. } => ErrorCode::UnknownToken,
            NetError::NoSuchParam { .. } => ErrorCode::Unsupported,
            // A write the rule of encapsulated nets refuses (PROTOCOL.md §3): an
            // `inject` outside the ports of an encapsulated net, at the top
            // level or by path, or at any place of a net inside an
            // encapsulated net. Every `why` is the one code.
            NetError::EncapsulatedNet { .. } => ErrorCode::EncapsulatedNet,
            // A query's filter that asks what cannot be asked of a place it
            // covers (§13.2), such as equality on a key that is a number
            // with a fraction: the request's filter is wrong.
            NetError::FilterRefused(_) => ErrorCode::InvalidParams,
            // A token whose key its place cannot take, a number that is not
            // finite or a key function that panics on it: the token brought
            // is refused, as one that does not decode is.
            NetError::KeyRefused(_) => ErrorCode::InvalidToken,
            // A launch while a function the engine abandoned has not
            // returned (§6.3).
            NetError::FunctionStillRunning(_) => ErrorCode::FunctionStillRunning,
            // A launch no thread can be had for: its transition is not
            // inline.
            NetError::ThreadUnavailable(_) => ErrorCode::ThreadUnavailable,
            // A launch of an async transition function no executor took,
            // and a wait the owner's thread would block for one: the host's
            // executor.
            NetError::NoSpawner(_) => ErrorCode::NoSpawner,
            NetError::WaitWouldBlock(_) => ErrorCode::WaitWouldBlock,
            // The refusals of a launch, in the library's order (§6.3): held
            // still, not enabled, not due, outranked, waiting for a
            // free token, waiting for a thread.
            NetError::NetHeld(_) => ErrorCode::NetHeld,
            // A change into a subnet a firing of the net around holds at its
            // ports (§12.3), at a port included: the core names the holding
            // transition.
            NetError::SubnetHeld { .. } => ErrorCode::HeldByFiring,
            NetError::NotEnabled { .. } => ErrorCode::NotEnabled,
            NetError::NotDue(_) => ErrorCode::NotDue,
            NetError::Outranked(_) => ErrorCode::Outranked,
            NetError::TokensBeingRead { .. } => ErrorCode::TokensBeingRead,
            NetError::CarrierBusy { .. } => ErrorCode::CarrierBusy,
            NetError::WaitingForThread(_) => ErrorCode::WaitingForThread,
            // A selector, a priority, a guard or a filter that failed before
            // any launch.
            NetError::SelectionFailed(_) => ErrorCode::NetFunctionFailed,
            // A launch of nothing reserved (PROTOCOL.md §6.3).
            NetError::NotReserved(_) => ErrorCode::NotReserved,
            // A launch handed a number that is not finite: the request's
            // `value` is wrong. JSON spells no such number, so only a
            // program's own call meets it.
            NetError::LaunchValueNotFinite { .. } => ErrorCode::InvalidParams,
            // An `advance` or a `set_clock_rate` of the real clock, or an
            // `advance` that something due comes before.
            NetError::ClockNotSimulated => ErrorCode::ClockNotSimulated,
            NetError::DueFirst(_) => ErrorCode::DueFirst,
            // A write that would break a place's limit, refused whole
            // (PROTOCOL.md §3): an `inject`, a control's, a `load`'s.
            NetError::PlaceFull { .. } => ErrorCode::PlaceFull,
            NetError::BelowMinimum { .. } => ErrorCode::BelowMinimum,
            // A net that arrives where an arc that takes from the place
            // reaches one of its places with a capacity and declares no
            // most: the token brought is refused, as one that does not
            // decode is.
            NetError::ReachWithoutMost { .. } | NetError::NetsShareName { .. } => {
                ErrorCode::InvalidToken
            }
            // An `advance` to an instant before the clock's reading or past
            // the last it keeps, or to the next time anything is due with
            // nothing due, and a rate or a start a clock cannot have: the
            // request's parameters are wrong.
            NetError::BeforeNow { .. }
            | NetError::PastLastInstant { .. }
            | NetError::NothingDue
            | NetError::InvalidClockRate { .. }
            | NetError::InvalidClockStart { .. } => ErrorCode::InvalidParams,
            _ => ErrorCode::Internal,
        },
        CoreError::Load(error) => match error {
            LoadError::InvalidParams(_) => ErrorCode::InvalidParams,
            LoadError::Build(_) | LoadError::Other(_) => ErrorCode::LoadFailed,
        },
        CoreError::Filter(error) => match error {
            // A filter of no shape, a function the runner does not have, a
            // filter over all, or one that asks what cannot
            // be asked of a place it covers: the request's parameters are
            // wrong.
            FilterError::Shape(_) | FilterError::Refused(_) => ErrorCode::InvalidParams,
            // A port its subnet place does not have, or a port beside a
            // place that is no subnet place (PROTOCOL.md §12.7).
            FilterError::UnknownPlace(_) | FilterError::UnknownPort { .. } => {
                ErrorCode::UnknownPlace
            }
        },
        CoreError::Press(error) => match error {
            PressError::UnknownControl { .. } => ErrorCode::UnknownControl,
            // The type, an option not listed, a number out of range: the
            // request's `value` is wrong.
            PressError::WrongKind { .. } => ErrorCode::InvalidParams,
            // A control's command is refused by the refusal's own code, as
            // the same command from the program is (§6.6): a fire, a
            // launch or a cancel as a named `fire`, a `launch` or a
            // `cancel` is, and a switch as `switch_on` is.
            PressError::Fire(error)
            | PressError::Launch(error)
            | PressError::Cancel(error)
            | PressError::Switch(error) => code_of(CoreError::Net(error)),
            // A write of tokens as an `inject` is: `place_full`,
            // `below_minimum`, `unknown_place`, `unknown_token`; a token
            // of another type is `invalid_token`, one a firing reads,
            // which stays, `tokens_being_read`, and one whose net has a
            // firing reserved or in flight, which stays too, `carrier_busy`;
            // a write at a port of a subnet a firing holds, `held_by_firing`.
            PressError::Write(error) => match error {
                NetError::TypeMismatch { .. } => ErrorCode::InvalidToken,
                NetError::BeingRead { .. } => ErrorCode::TokensBeingRead,
                NetError::InFlight { .. } => ErrorCode::CarrierBusy,
                error => code_of(CoreError::Net(error)),
            },
            // A parameter as `set_param` answers it: a name the net has no
            // parameter by, or a value not of its type, `invalid_params`.
            PressError::SetParam(error) => match error {
                NetError::NoSuchParam { .. } | NetError::ParamTypeMismatch { .. } => {
                    ErrorCode::InvalidParams
                }
                error => code_of(CoreError::Net(error)),
            },
            // The control's function refused in its own words, as one that
            // raises is in Python.
            _ => ErrorCode::Internal,
        },
    }
}

/// The words of `error` for a reader outside the process (PROTOCOL.md §3):
/// each place and transition by its name alone, a token by its number, and
/// each net in the library's name for it, which a caller that knows the net
/// renames ([`renamed`]); a factory's net that did not build, whose nets
/// are not loaded, as the wire names such a net ([`load_words`]); and a
/// control's own refusal and a request's filter in their own words.
pub(crate) fn outside_words(error: CoreError<'_>) -> String {
    match error {
        CoreError::Command(error) => error.message_naming(None, None),
        CoreError::Net(error) => error.message_naming(None, None),
        CoreError::Load(error) => load_words(error),
        CoreError::Filter(error) => error.to_string(),
        CoreError::Press(error) => match error {
            PressError::Fire(refused)
            | PressError::Launch(refused)
            | PressError::Cancel(refused)
            | PressError::Write(refused)
            | PressError::Switch(refused)
            | PressError::SetParam(refused) => refused.message_naming(None, None),
            other => other.to_string(),
        },
    }
}

/// `text`, words of a factory's, which names nets of its own alone: each by
/// the core's id as one that is not loaded, and no other id it spells as the
/// core's messages do ([`petritype::for_a_reader`]).
pub(crate) fn of_nets_not_loaded(text: &str) -> String {
    petritype::for_a_reader(text, &mut |_| {
        WireNet::NotLoaded { template: None }.to_string()
    })
}

/// The words of a factory's error: a net given to a place with a firing
/// reserved or in flight, the transition by its name alone and each net of
/// the way to it as a net that is not loaded; a launch or a cancel
/// control's transition the net does not have, without its id; any other in
/// its own words ([`of_nets_not_loaded`]).
pub(crate) fn load_words(error: &LoadError) -> String {
    if let LoadError::Build(
        BuildError::LaunchControlNode { transition, .. }
        | BuildError::CancelControlNode { transition, .. },
    ) = error
        && transition.starts_with("TransitionId(")
    {
        return error.to_string().replacen(
            transition.as_str(),
            "a transition this net does not have",
            1,
        );
    }
    let LoadError::Build(BuildError::InFlight {
        transition,
        name,
        names,
        ..
    }) = error
    else {
        return of_nets_not_loaded(&error.to_string());
    };
    let words = error.to_string().replacen(
        &format!("transition {name:?} ({transition:?})"),
        &format!("transition {name:?}"),
        1,
    );
    let nets: Vec<(&str, Named)> = names
        .iter()
        .flat_map(|names| {
            std::iter::once(("in ", names.net.as_str()))
                .chain(names.carrier.as_deref().map(|carrier| ("inside ", carrier)))
        })
        .map(|(lead, core)| (lead, Named::not_loaded_named(core)))
        .collect();
    renamed(&words, &nets)
}

/// How the runner's text names a net: the loaded net by the name `load`
/// gave it, `net "controls"`; an inner net by its template and nested id,
/// `net "Cabin" (nested_id 17)`, or by its nested id alone when no template
/// built it, `the net with nested_id 17`; and a net that is not loaded, one
/// a transition function built itself, say, `net "Cabin" (not loaded)`, or
/// `a net that is not loaded`. The core names a net with no template by
/// its id's `Debug` form, `NetId(17)`, which the wire spells nowhere else.
#[derive(Debug, Clone)]
pub(crate) enum WireNet {
    /// The loaded net, by its name in `describe`.
    Loaded(&'static str),
    /// An inner net: the template that built it, if one did, and its
    /// nested id.
    Inner {
        template: Option<String>,
        nested_id: NetId,
    },
    /// A net that is not loaded, by the template that built it, if one did.
    NotLoaded { template: Option<String> },
}

impl WireNet {
    /// A net the runner does not know, which the core names `core`, by the
    /// id `id` when it is known: not loaded, and built by a template when
    /// `core` is not the id's `Debug` form (with no id, any `NetId(7)`).
    pub(crate) fn not_loaded(core: &str, id: Option<NetId>) -> WireNet {
        let unnamed = match id {
            Some(id) => core == format!("{id:?}"),
            None => core
                .strip_prefix("NetId(")
                .and_then(|rest| rest.strip_suffix(')'))
                .and_then(|number| number.parse::<u64>().ok().map(|n| n.to_string() == number))
                .unwrap_or(false),
        };
        WireNet::NotLoaded {
            template: (!unnamed).then(|| core.to_owned()),
        }
    }

    /// How a sentence names this net first, and how it names it again: in
    /// full both times, but for a net that is not loaded and has no
    /// template, `that net` again, so that it does not read as another.
    pub(crate) fn phrases(&self) -> (String, String) {
        let first = self.to_string();
        let again = match self {
            WireNet::NotLoaded { template: None } => "that net".to_owned(),
            _ => first.clone(),
        };
        (first, again)
    }
}

impl fmt::Display for WireNet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireNet::Loaded(name) => write!(f, "net {name:?}"),
            WireNet::Inner {
                template: Some(template),
                nested_id,
            } => write!(f, "net {template:?} (nested_id {nested_id})"),
            WireNet::Inner {
                template: None,
                nested_id,
            } => write!(f, "the net with nested_id {nested_id}"),
            WireNet::NotLoaded {
                template: Some(template),
            } => write!(f, "net {template:?} (not loaded)"),
            WireNet::NotLoaded { template: None } => f.write_str("a net that is not loaded"),
        }
    }
}

/// One net, as a refusal of the core's names it and as the wire does.
#[derive(Debug, Clone)]
pub(crate) struct Named {
    /// The core's name for it: its template, or its id's `Debug` form.
    core: String,
    wire: WireNet,
}

impl Named {
    /// `net`, which is the loaded net when `loaded` gives its name.
    pub(crate) fn new(net: &Net, loaded: Option<&'static str>) -> Named {
        let template = net.template();
        Named {
            core: core_name(net),
            wire: match loaded {
                Some(name) => WireNet::Loaded(name),
                None => WireNet::Inner {
                    template: template.map(str::to_owned),
                    nested_id: net.id(),
                },
            },
        }
    }

    /// `net`, of the tree of the loaded net `loaded`, given by its id and
    /// the name `load` gave it: that net by its name, and any other as a
    /// net inside.
    pub(crate) fn in_tree(net: &Net, (id, name): (NetId, &'static str)) -> Named {
        Named::new(net, (net.id() == id).then_some(name))
    }

    /// A net that is not loaded, which the core names `core`, its template
    /// or its id's `Debug` form, and which is gone.
    pub(crate) fn not_loaded_named(core: &str) -> Named {
        Named {
            core: core.to_owned(),
            wire: WireNet::not_loaded(core, None),
        }
    }

    /// `net`, which is not loaded: one a factory handed back, or a net
    /// inside it.
    pub(crate) fn not_loaded(net: &Net) -> Named {
        Named {
            core: core_name(net),
            wire: WireNet::NotLoaded {
                template: net.template().map(str::to_owned),
            },
        }
    }

    /// How the wire names it.
    pub(crate) fn wire(&self) -> &WireNet {
        &self.wire
    }
}

/// The core's name for `net` in its sentences: its template, or its id's
/// `Debug` form.
fn core_name(net: &Net) -> String {
    net.template()
        .map_or_else(|| format!("{:?}", net.id()), str::to_owned)
}

/// `words`, a sentence of the core's, with each net of `nets`, in the order
/// the sentence names them, named as the wire names it: where the core
/// writes `{lead}net {core:?}`, `lead` being the words just before, as in
/// `in net "NetId(9)"`, the sentence says `{lead}` and the wire's name. A
/// net not found after the one before it is left in the core's words, and
/// so is every net after it.
pub(crate) fn renamed(words: &str, nets: &[(&str, Named)]) -> String {
    let mut said = String::with_capacity(words.len());
    let mut rest = words;
    for (lead, named) in nets {
        let core = format!("{lead}net {:?}", named.core);
        let Some(at) = rest.find(&core) else {
            break;
        };
        said.push_str(&rest[..at]);
        said.push_str(lead);
        said.push_str(&named.wire.to_string());
        rest = &rest[at + core.len()..];
    }
    said.push_str(rest);
    said
}

/// The nets a refusal of a request's write can name: the net written to,
/// and the nearest encapsulated net around it, if there is one.
#[derive(Debug)]
pub(crate) struct Reached {
    pub(crate) net: Named,
    pub(crate) around: Option<Named>,
}

/// The message of a [`NetError::EncapsulatedNet`] that a request's write met,
/// the core's ([`NetError::message_naming`]) with each net named as the
/// wire names it ([`WireNet`]).
///
/// A net is renamed only when it is the one `reached` expects there, under
/// the core's name for it: the net written to for the refused net, and the
/// nearest encapsulated net around it for the net of [`EncapsulatedRefusal::Around`].
/// So a template that looks like an id names its own net. `None`, the
/// message staying the core's, for any other error, for a name that is not
/// the expected net's, and for a refusal no request meets: an import, and a
/// transition function's ([`EncapsulatedRefusal::Undeclared`],
/// [`EncapsulatedRefusal::Deeper`]).
pub(crate) fn encapsulated_message(error: CoreError<'_>, reached: &Reached) -> Option<String> {
    let (CoreError::Net(error) | CoreError::Command(CommandError::Net(error))) = error else {
        return None;
    };
    let NetError::EncapsulatedNet {
        net,
        place: Some(_),
        why,
        ..
    } = error
    else {
        return None;
    };
    let wire = |core: &str, named: Option<&Named>| {
        named
            .filter(|named| named.core == core)
            .map(|named| named.wire.phrases())
    };
    let net = wire(net, Some(&reached.net))?;
    let around = match why {
        EncapsulatedRefusal::NotAPort => None,
        EncapsulatedRefusal::Around { net: around } => Some(wire(around, reached.around.as_ref())?),
        _ => return None,
    };
    Some(named_message(error, Some(&net), around.as_ref()))
}

/// [`NetError::message_naming`], each net given as the pair of phrases
/// [`WireNet::phrases`] gives.
pub(crate) fn named_message(
    error: &NetError,
    net: Option<&(String, String)>,
    around: Option<&(String, String)>,
) -> String {
    fn pair(phrases: &(String, String)) -> (&str, &str) {
        (&phrases.0, &phrases.1)
    }
    error.message_naming(net.map(pair), around.map(pair))
}

#[cfg(test)]
mod tests {
    use super::*;
    use petritype::{JsonCommand, Net, NetBuilder, PlaceId, TokenId, TransitionId};
    use serde_json::json;

    fn place(n: u32) -> PlaceId {
        serde_json::from_value(json!(n)).unwrap()
    }

    fn command(error: CommandError) -> ErrorCode {
        code_of(CoreError::Command(&error))
    }

    fn net(error: NetError) -> ErrorCode {
        code_of(CoreError::Net(&error))
    }

    fn load(error: LoadError) -> ErrorCode {
        code_of(CoreError::Load(&error))
    }

    fn press(error: PressError) -> ErrorCode {
        code_of(CoreError::Press(&error))
    }

    /// A write that would break a place's limit is `place_full` or
    /// `below_minimum`, whether it came from a command, the net's own call
    /// or an inject control's press; a net refused on arrival for a reach
    /// with no most is `invalid_token`.
    #[test]
    fn a_write_that_breaks_a_limit_has_a_code_of_its_own() {
        use petritype::control::{Control, Value};
        use petritype::{Command, TakeArc};
        let mut b = NetBuilder::new();
        b.exposed();
        let float = b.place::<u32>("Float");
        let shelf = b.place::<u32>("Shelf");
        b.serializable(shelf);
        b.minimum(float, 2);
        b.capacity(shelf, 1);
        b.seed(float, [1, 2]);
        b.seed(shelf, [9]);
        b.control(Control::inject("add", "Add", shelf, |_, _| 1));
        let mut n = b.build().unwrap();
        let (first, _) = n.tokens(float.id()).next().unwrap();
        assert_eq!(
            net(n.remove(float.id(), first).unwrap_err()),
            ErrorCode::BelowMinimum
        );
        assert_eq!(
            command(
                n.apply(Command::set_tokens(float, Vec::<u32>::new()))
                    .unwrap_err()
            ),
            ErrorCode::BelowMinimum
        );
        assert_eq!(net(n.try_put(shelf, 2).unwrap_err()), ErrorCode::PlaceFull);
        assert_eq!(
            command(
                n.apply_json(JsonCommand::Extend {
                    place: "Shelf".into(),
                    tokens: vec![json!(3)],
                })
                .unwrap_err()
            ),
            ErrorCode::PlaceFull
        );
        assert_eq!(
            press(n.press("add", Value::None).unwrap_err()),
            ErrorCode::PlaceFull
        );

        let mut inner = NetBuilder::new();
        let seats = inner.place::<u32>("Seats");
        inner.port(seats);
        inner.capacity(seats, 1);
        let mut b = NetBuilder::new();
        b.exposed();
        let stop = b.place_nested::<Net>("Stop");
        b.transition(
            "Board",
            (TakeArc::new(stop).reaching(["Seats"]).named("bus"),),
            (stop.named("bus").passing_on("bus"),),
            |bus: petritype::Lent<Net>| (bus.pass_on(),),
        );
        let mut n = b.build().unwrap();
        let refused = n.try_put(stop, inner.build().unwrap()).unwrap_err();
        assert!(
            matches!(refused, NetError::ReachWithoutMost { .. }),
            "{refused:?}"
        );
        assert_eq!(net(refused), ErrorCode::InvalidToken);
    }

    /// A token whose nets share a name is an invalid token, as one whose
    /// net a reach could not reserve room in is.
    #[test]
    fn a_token_whose_nets_share_a_name_is_an_invalid_token() {
        #[derive(Debug)]
        struct Twins(Net, Net);
        impl petritype::Nested for Twins {
            fn nets(&self) -> Vec<(&str, &Net)> {
                vec![("twin", &self.0), ("twin", &self.1)]
            }
            fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
                vec![("twin", &mut self.0), ("twin", &mut self.1)]
            }
        }
        let mut b = NetBuilder::new();
        b.exposed();
        let pairs = b.place_nested::<Twins>("Pairs");
        let mut n = b.build().unwrap();
        let empty = || NetBuilder::new().build().unwrap();
        let refused = n.try_put(pairs, Twins(empty(), empty())).unwrap_err();
        assert!(
            matches!(refused, NetError::NetsShareName { .. }),
            "{refused:?}"
        );
        assert_eq!(net(refused), ErrorCode::InvalidToken);
    }

    #[test]
    fn press_errors_map_to_unknown_control_invalid_params_and_internal() {
        use petritype::control::{Control, Value};
        let mut b = NetBuilder::new();
        b.control(Control::button("no", "No", |_, _| Err("no".into())));
        b.control(Control::button("yes", "Yes", |_, _| Ok(None)));
        let mut net = b.build().unwrap();
        let mut code = |name: &str, value: Value| press(net.press(name, value).unwrap_err());
        assert_eq!(code("maybe", Value::None), ErrorCode::UnknownControl);
        assert_eq!(code("yes", Value::Bool(true)), ErrorCode::InvalidParams);
        assert_eq!(code("no", Value::None), ErrorCode::Internal);
    }

    /// A control's command refused has the refusal's own code, never
    /// `internal`: as the same write, switch, parameter change, fire,
    /// launch or cancel from the program has, and as `set_param` answers a
    /// parameter.
    #[test]
    fn a_control_s_command_refused_has_the_refusal_s_own_code() {
        use std::any::Any;
        use std::sync::{Arc, Barrier};

        use petritype::control::{Control, Value};
        use petritype::{Command, Lent, ReadArc, TakeArc};

        let (started, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let (starts, held) = (Arc::clone(&started), Arc::clone(&gate));
        let mut elsewhere = NetBuilder::new();
        let foreign = elsewhere.place::<u32>("Shelf");
        let mut b = NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        let full = b.place::<u32>("Full");
        let held_back = b.place::<u32>("Held Back");
        b.seed(shelf, [1]);
        b.seed(full, [2]);
        b.seed(held_back, [3]);
        b.capacity(full, 1);
        b.minimum(held_back, 1);
        b.param("speed", 1_u32);
        let look = b
            .transition(
                "Look",
                (ReadArc::new(shelf).named("shelf"),),
                (),
                move |_: &u32| {
                    starts.wait();
                    held.wait();
                },
            )
            .waits_for_launch()
            .id();
        // A transition of a net with more of them: out of range here.
        let other = {
            let p = elsewhere.place::<u32>("P");
            elsewhere.transition("A", (TakeArc::new(p).named("p"),), (), |_: Lent<u32>| ());
            elsewhere
                .transition("B", (TakeArc::new(p).named("p"),), (), |_: Lent<u32>| ())
                .id()
        };
        let first = |net: &Net, place: petritype::PlaceRef<u32>| {
            net.tokens(place.id()).next().expect("a token").0
        };
        let cases: Vec<(&str, Control, ErrorCode)> = vec![
            (
                "foreign",
                Control::button("foreign", "", move |_, _| {
                    Ok(Some(Command::put(foreign, 1)))
                }),
                ErrorCode::UnknownPlace,
            ),
            (
                "mistyped",
                Control::button("mistyped", "", move |_, _| {
                    let tokens: Vec<Box<dyn Any + Send + Sync>> = vec![Box::new("one")];
                    Ok(Some(Command::Extend {
                        place: shelf.id(),
                        tokens,
                        net: None,
                    }))
                }),
                ErrorCode::InvalidToken,
            ),
            (
                "overfull",
                Control::button("overfull", "", move |_, _| Ok(Some(Command::put(full, 9)))),
                ErrorCode::PlaceFull,
            ),
            (
                "below",
                Control::button("below", "", move |_, net| {
                    Ok(Some(Command::remove(held_back, first(net, held_back))))
                }),
                ErrorCode::BelowMinimum,
            ),
            (
                "gone",
                Control::button("gone", "", move |_, net| {
                    Ok(Some(Command::remove(full, first(net, shelf))))
                }),
                ErrorCode::UnknownToken,
            ),
            (
                "read",
                Control::button("read", "", move |_, net| {
                    Ok(Some(Command::remove(shelf, first(net, shelf))))
                }),
                ErrorCode::TokensBeingRead,
            ),
            (
                "reread",
                Control::button("reread", "", move |_, net| {
                    Ok(Some(Command::replace(shelf, first(net, shelf), 5)))
                }),
                ErrorCode::TokensBeingRead,
            ),
            (
                "switch",
                Control::button("switch", "", move |_, _| {
                    Ok(Some(Command::switch_off(other)))
                }),
                ErrorCode::UnknownTransition,
            ),
            (
                "fire",
                Control::button("fire", "", move |_, _| Ok(Some(Command::fire(other)))),
                ErrorCode::UnknownTransition,
            ),
            (
                "no_param",
                Control::button("no_param", "", |_, _| {
                    Ok(Some(Command::set_param("slow", 1_u32)))
                }),
                ErrorCode::InvalidParams,
            ),
            (
                "param_type",
                Control::button("param_type", "", |_, _| {
                    Ok(Some(Command::set_param("speed", 1_i64)))
                }),
                ErrorCode::InvalidParams,
            ),
            (
                "launch",
                Control::button("launch", "", move |_, _| {
                    Ok(Some(Command::launch(look, Value::None)))
                }),
                ErrorCode::NotReserved,
            ),
            (
                "cancel",
                Control::button("cancel", "", move |_, _| Ok(Some(Command::cancel(look)))),
                ErrorCode::NotReserved,
            ),
        ];
        for (_, control, _) in &cases {
            b.control(control.clone());
        }
        let mut net = b.build().unwrap();
        // `Look` reads the shelf's token, reserved then launched, until the
        // test lets it go.
        let reading = net.fire(look).unwrap().expect("named");
        for (name, _, code) in &cases {
            if *name == "read" {
                net.launch(reading.id(), Value::None).unwrap();
                started.wait();
            }
            let refused = net.press(name, Value::None).unwrap_err();
            assert_eq!(press(refused), *code, "{name}");
        }
        gate.wait();
        assert!(net.wait(&[reading]).unwrap()[0].landed());
        let held: Vec<usize> = [shelf, full, held_back]
            .iter()
            .map(|place| net.count(place.id()))
            .collect();
        assert_eq!(held, [1, 1, 1], "nothing changed");
    }

    /// A control's command that would send away a token whose net has a
    /// firing reserved or in flight, a removal, a replacement or a set of
    /// its place's tokens, is `carrier_busy`: the token stays.
    #[test]
    fn a_control_s_command_that_would_send_a_busy_carrier_away_is_carrier_busy() {
        use petritype::control::{Control, Value};
        use petritype::{Command, Lent, TakeArc};

        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        b.seed(inbox, [1]);
        let work = b
            .transition(
                "Work",
                (TakeArc::new(inbox).named("job"),),
                (),
                |_: Lent<u32>| (),
            )
            .waits_for_launch()
            .id();
        let worker = b.build().unwrap();
        let mut b = NetBuilder::new();
        let dock = b.place_nested::<Net>("Dock");
        b.seed(dock, [worker]);
        let first = move |net: &Net| net.tokens(dock.id()).next().expect("the worker").0;
        let cases = [
            Control::button("remove", "", move |_, net| {
                Ok(Some(Command::remove(dock, first(net))))
            }),
            Control::button("replace", "", move |_, net| {
                let other = NetBuilder::new().build().map_err(|e| e.to_string())?;
                Ok(Some(Command::replace(dock, first(net), other)))
            }),
            Control::button("set", "", move |_, _| {
                Ok(Some(Command::set_tokens(dock, Vec::<Net>::new())))
            }),
        ];
        for control in &cases {
            b.control(control.clone());
        }
        let mut net = b.build().unwrap();
        let token = first(&net);
        net.nested_scope(dock.id(), token, |nets| {
            nets[0].1.fire(work).unwrap().expect("reserved")
        })
        .unwrap();
        for name in ["remove", "replace", "set"] {
            let refused = net.press(name, Value::None).unwrap_err();
            assert_eq!(press(refused), ErrorCode::CarrierBusy, "{name}");
        }
        assert_eq!(net.tokens(dock.id()).next().map(|(id, _)| id), Some(token));
    }

    /// A control's command that would bring in a net with a firing reserved,
    /// going by another clock, is `carrier_busy`, whether it puts the net or
    /// replaces a token with it.
    #[test]
    fn a_control_s_command_bringing_in_a_busy_net_is_carrier_busy() {
        use petritype::control::{Control, Value};
        use petritype::{Command, Lent, TakeArc};

        fn reserving() -> Result<Net, String> {
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("In");
            b.seed(inbox, [1]);
            b.transition(
                "Work",
                (TakeArc::new(inbox).named("job"),),
                (),
                |_: Lent<u32>| (),
            )
            .waits_for_launch();
            let mut net = b.build().map_err(|e| e.to_string())?;
            net.step().map_err(|e| e.to_string())?;
            Ok(net)
        }
        let mut b = NetBuilder::new();
        let dock = b.place_nested::<Net>("Dock");
        b.seed(dock, [NetBuilder::new().build().unwrap()]);
        b.control(Control::button("put", "", move |_, _| {
            Ok(Some(Command::put(dock, reserving()?)))
        }));
        b.control(Control::button("replace", "", move |_, net| {
            let token = net.tokens(dock.id()).next().expect("the net").0;
            Ok(Some(Command::replace(dock, token, reserving()?)))
        }));
        let mut net = b.build().unwrap();
        for name in ["put", "replace"] {
            let refused = net.press(name, Value::None).unwrap_err();
            assert_eq!(press(refused), ErrorCode::CarrierBusy, "{name}");
        }
        assert_eq!(net.count(dock.id()), 1);
    }

    /// A launch no thread can be had for, of a transition or by a fire
    /// control, is `thread_unavailable`.
    #[test]
    fn a_launch_no_thread_can_be_had_for_is_thread_unavailable() {
        use petritype::control::{Control, Value};
        use petritype::{Lent, TakeArc};
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1]);
        let away = b
            .transition(
                "Away",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id();
        b.control(Control::fire("away", "Away", away));
        let mut n = b.build().unwrap();
        n.set_thread_starter(|_| Err(std::io::Error::other("no threads here")));
        assert_eq!(net(n.fire(away).unwrap_err()), ErrorCode::ThreadUnavailable);
        assert_eq!(
            press(n.press("away", Value::None).unwrap_err()),
            ErrorCode::ThreadUnavailable
        );
    }

    /// A launch of an async function no executor takes is `no_spawner`, and
    /// a fire that would wait for one whose executor runs on the calling
    /// thread is `wait_would_block`.
    #[test]
    fn an_async_launch_with_no_executor_or_a_wait_that_blocks_it_has_its_code() {
        use petritype::{Launch, Loan, Spawner, TakeArc};
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1]);
        let fetch = b
            .transition_async(
                "Fetch",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Loan<u32>| async move { (n.pass_on(),) },
            )
            .id();
        let mut n = b.build().unwrap();
        assert_eq!(net(n.fire(fetch).unwrap_err()), ErrorCode::NoSpawner);
        let tasks = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = std::sync::Arc::clone(&tasks);
        n.set_spawner(Spawner::on_calling_thread(move |task| {
            kept.lock().unwrap().push(task);
            Ok(())
        }))
        .unwrap();
        assert_eq!(
            net(n.fire_with(fetch, Launch::WAIT).unwrap_err()),
            ErrorCode::WaitWouldBlock
        );
        assert_eq!(n.count(inbox.id()), 1, "refused before its launch");
    }

    /// Each refusal of a named launch, produced the honest way, maps to its
    /// own code (PROTOCOL.md §3, §6.3): not enabled, outranked, waiting for
    /// a free token a reader holds, waiting for a thread, and a choice that
    /// could not be made, which failed before any launch. A press of a fire
    /// control maps as the `fire` it is.
    #[test]
    fn the_refusals_of_a_launch_map_to_their_own_codes() {
        use std::num::NonZeroUsize;
        use std::sync::{Arc, Barrier};

        use petritype::control::{Control, Value};
        use petritype::{Launch, Lent, Priority, ReadArc, TakeArc};

        // A reader held until the test lets it go, after it has started.
        let (started, gate) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let (starts, held) = (Arc::clone(&started), Arc::clone(&gate));
        let mut b = NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        let spare = b.place::<u32>("Spare");
        let odd = b.place::<u32>("Odd");
        b.seed(shelf, [1]);
        b.seed(spare, [2]);
        b.seed(odd, [3]);
        let look = b
            .transition(
                "Look",
                (ReadArc::new(shelf).named("shelf"),),
                (),
                move |_: &u32| {
                    starts.wait();
                    held.wait();
                },
            )
            .id();
        let take = b
            .transition(
                "Take",
                (TakeArc::new(shelf).named("shelf"),),
                (),
                |_: Lent<u32>| (),
            )
            .id();
        let low = b
            .transition(
                "Low",
                (TakeArc::new(spare).named("spare"),),
                (),
                |_: Lent<u32>| (),
            )
            .priority(-1.0)
            .id();
        let high = b
            .transition(
                "High",
                (TakeArc::new(spare).named("spare"),),
                (),
                |_: Lent<u32>| (),
            )
            .id();
        let nan = b
            .transition(
                "Nan",
                (TakeArc::new(odd).named("odd"),),
                (),
                |_: Lent<u32>| (),
            )
            .priority(Priority::function("nan", ("odd",), |_: &u32| f64::NAN))
            .id();
        b.control(Control::fire("low", "Low", low));
        let mut n = b.build().unwrap();
        // A priority that is not a number fails every choice of the net:
        // it is switched on last.
        n.switch_off(nan).unwrap();
        let one = Launch {
            threads: NonZeroUsize::new(1),
            wait: false,
        };

        assert_eq!(net(n.fire(low).unwrap_err()), ErrorCode::Outranked);
        assert_eq!(
            press(n.press("low", Value::None).unwrap_err()),
            ErrorCode::Outranked
        );
        n.switch_off(high).unwrap();
        n.switch_off(low).unwrap();
        assert_eq!(net(n.fire(high).unwrap_err()), ErrorCode::NotEnabled);
        n.switch_on(high).unwrap();

        n.fire_with(look, one).unwrap();
        started.wait();
        assert_eq!(net(n.fire(take).unwrap_err()), ErrorCode::TokensBeingRead);
        assert_eq!(
            net(n.fire_with(high, one).unwrap_err()),
            ErrorCode::WaitingForThread,
            "the one thread is the reader's"
        );
        gate.wait();
        n.switch_on(nan).unwrap();
        assert_eq!(net(n.fire(nan).unwrap_err()), ErrorCode::NetFunctionFailed);
    }

    /// A net with one serializable place, its port, one plain place and one
    /// serializable parameter, for errors produced the honest way.
    fn sample() -> Net {
        let mut b = NetBuilder::new();
        let numbers = b.place::<u32>("Numbers");
        b.place::<String>("Notes");
        b.serializable(numbers);
        b.port(numbers);
        b.key(numbers, "n", |n: &u32| *n);
        b.key(numbers, "half", |n: &u32| f64::from(*n) / 2.0);
        b.key(numbers, "odd", |n: &u32| n % 2 == 1);
        b.serializable_param("limit", 1_u32);
        b.param("secret", "s3cret".to_owned());
        b.build().unwrap()
    }

    fn apply(command: JsonCommand) -> CommandError {
        sample().apply_json(command).unwrap_err()
    }

    #[test]
    fn unknown_place_name() {
        let e = apply(JsonCommand::Extend {
            place: "Nope".into(),
            tokens: vec![json!(1)],
        });
        assert_eq!(command(e), ErrorCode::UnknownPlace);
    }

    #[test]
    fn unknown_transition_name() {
        let e = apply(JsonCommand::SwitchOn {
            transition: "Nope".into(),
        });
        assert_eq!(command(e), ErrorCode::UnknownTransition);
    }

    /// A launch or a cancel naming both a transition and a firing, or
    /// neither, is answered as the `launch` request answers it.
    #[test]
    fn a_launch_naming_no_one_reservation_is_invalid_params() {
        let e = apply(JsonCommand::Launch {
            transition: None,
            firing: None,
            value: petritype::control::Value::None,
        });
        assert_eq!(command(e), ErrorCode::InvalidParams);
        let e = apply(JsonCommand::Cancel {
            transition: Some("Nope".into()),
            firing: Some(petritype::FiringId::new(1)),
        });
        assert_eq!(command(e), ErrorCode::InvalidParams);
    }

    #[test]
    fn not_serializable() {
        let e = apply(JsonCommand::Extend {
            place: "Notes".into(),
            tokens: vec![json!("x")],
        });
        assert_eq!(command(e), ErrorCode::NotSerializable);
    }

    #[test]
    fn invalid_token() {
        let e = apply(JsonCommand::Extend {
            place: "Numbers".into(),
            tokens: vec![json!("seven")],
        });
        assert_eq!(command(e), ErrorCode::InvalidToken);
    }

    #[test]
    fn no_such_param_name_is_invalid_params() {
        let e = apply(JsonCommand::SetParam {
            param: "speed".into(),
            value: json!(1),
        });
        assert!(matches!(e, CommandError::NoSuchParamName { .. }));
        assert_eq!(command(e), ErrorCode::InvalidParams);
    }

    /// A place of bare nets, serializable and the net's port, with one
    /// template, `Box`: an `Items` place of numbers and a `size` parameter.
    fn yard() -> Net {
        #[derive(Clone, serde::Serialize, serde::Deserialize)]
        struct Size(u32);
        let mut templates = petritype::Templates::new();
        templates.register("Box", |_: &petritype::Params| {
            let mut b = NetBuilder::new();
            let items = b.place::<u32>("Items");
            b.serializable(items);
            b.serializable_param("size", Size(1));
            b.build()
        });
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let yard = b.place_nested::<Net>("Yard");
        b.serializable(yard);
        b.port(yard);
        b.build().unwrap()
    }

    fn inject_net(saved: serde_json::Value) -> Result<(), CommandError> {
        yard()
            .apply_json(JsonCommand::Extend {
                place: "Yard".into(),
                tokens: vec![saved],
            })
            .map(drop)
    }

    #[test]
    fn a_nested_token_the_core_refuses_is_invalid_token() {
        assert!(inject_net(json!({"template": "Box", "marking": {"Items": [1]}})).is_ok());
        for (saved, why) in [
            (
                json!({"template": "Crate", "marking": {}}),
                "an unknown template",
            ),
            (
                json!({"template": "Box", "marking": {}, "params": {"weight": 3}}),
                "a parameter the template does not declare",
            ),
            (
                json!({"template": "Box", "marking": {}, "params": {"size": "big"}}),
                "a parameter value that does not decode",
            ),
            (
                json!({"template": "Box", "marking": {"Shelf": []}}),
                "an unknown inner place",
            ),
            (
                json!({"template": "Box", "marking": {"Items": ["one"]}}),
                "an inner token that does not decode",
            ),
            (
                json!({"template": "Box", "marking": {}, "switched_on": {"Pack": true}}),
                "an unknown inner transition",
            ),
        ] {
            let e = inject_net(saved).expect_err(why);
            assert!(matches!(e, CommandError::InvalidToken { .. }), "{why}: {e}");
            assert_eq!(command(e), ErrorCode::InvalidToken, "{why}");
        }
    }

    /// A parameter the net has, given without `serializable_param`, cannot
    /// cross the wire: this runtime cannot set it from there.
    #[test]
    fn param_not_serializable_is_unsupported() {
        let e = apply(JsonCommand::SetParam {
            param: "secret".into(),
            value: json!("new"),
        });
        assert!(matches!(e, CommandError::ParamNotSerializable { ref name } if name == "secret"));
        assert_eq!(command(e), ErrorCode::Unsupported);
    }

    #[test]
    fn invalid_param_value_is_invalid_params() {
        let e = apply(JsonCommand::SetParam {
            param: "limit".into(),
            value: json!("lots"),
        });
        assert_eq!(command(e), ErrorCode::InvalidParams);
    }

    #[test]
    fn a_wrapped_net_error_maps_as_the_net_error() {
        let e = apply(JsonCommand::Remove {
            place: "Numbers".into(),
            token: serde_json::from_value::<TokenId>(json!(99)).unwrap(),
        });
        assert!(matches!(e, CommandError::Net(NetError::NoSuchToken { .. })));
        assert_eq!(command(e), ErrorCode::UnknownToken);
    }

    #[test]
    fn a_write_outside_the_ports_of_an_encapsulated_net_is_encapsulated_net() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let ledger = b.place::<u32>("Ledger");
        b.serializable(inbox);
        b.serializable(ledger);
        b.port(inbox);
        let mut encapsulated = b.build().unwrap();
        let e = encapsulated
            .apply_json(JsonCommand::Extend {
                place: "Ledger".into(),
                tokens: vec![json!(1)],
            })
            .unwrap_err();
        assert!(matches!(
            e,
            CommandError::Net(NetError::EncapsulatedNet { .. })
        ));
        assert_eq!(command(e), ErrorCode::EncapsulatedNet);
        assert_eq!(ErrorCode::EncapsulatedNet.as_str(), "encapsulated_net");
    }

    /// An encapsulated post, `Inbox` its port and `Ledger` not, built by the
    /// template `template` when one is given.
    fn post(template: Option<&str>) -> Net {
        let build = |_: &petritype::Params| {
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            let ledger = b.place::<u32>("Ledger");
            b.serializable(inbox);
            b.serializable(ledger);
            b.port(inbox);
            b.build()
        };
        match template {
            Some(name) => {
                let mut templates = petritype::Templates::new();
                templates.register(name, build);
                templates.build(name, &petritype::Params::new()).unwrap()
            }
            None => build(&petritype::Params::new()).unwrap(),
        }
    }

    /// The `net` a refusal of the core's at `post`'s `Ledger` names it by.
    fn named_by_the_core(post: &mut Net) -> String {
        let error = post
            .apply_json(JsonCommand::Extend {
                place: "Ledger".into(),
                tokens: vec![json!(1)],
            })
            .unwrap_err();
        match error {
            CommandError::Net(NetError::EncapsulatedNet { net, .. }) => net,
            other => panic!("not a refusal: {other}"),
        }
    }

    #[test]
    fn a_net_is_named_on_the_wire_by_its_load_name_or_its_template_and_nested_id() {
        let mut bare = post(None);
        let mut cabin = post(Some("Cabin"));
        let (bare_id, cabin_id) = (bare.id(), cabin.id());
        let loaded = Named::new(&bare, Some("controls"));
        assert_eq!(loaded.wire.to_string(), "net \"controls\"");
        let inner = Named::new(&cabin, None);
        assert_eq!(
            inner.wire.to_string(),
            format!("net \"Cabin\" (nested_id {cabin_id})")
        );
        let unnamed = Named::new(&bare, None);
        assert_eq!(
            unnamed.wire.to_string(),
            format!("the net with nested_id {bare_id}")
        );
        // What the core calls each, so that a refusal's net is recognised.
        assert_eq!(loaded.core, named_by_the_core(&mut bare));
        assert_eq!(unnamed.core, format!("NetId({bare_id})"));
        assert_eq!(unnamed.core, named_by_the_core(&mut bare));
        assert_eq!(inner.core, named_by_the_core(&mut cabin));
    }

    #[test]
    fn a_net_that_is_not_loaded_is_named_by_its_template_or_as_one_not_loaded() {
        let id = post(None).id();
        let phrases = |wire: WireNet| wire.phrases();
        let bare = ("a net that is not loaded".to_owned(), "that net".to_owned());
        let cabin = "net \"Cabin\" (not loaded)".to_owned();
        assert_eq!(
            phrases(WireNet::not_loaded(&format!("{id:?}"), Some(id))),
            bare
        );
        assert_eq!(phrases(WireNet::not_loaded("NetId(70)", None)), bare);
        assert_eq!(
            phrases(WireNet::not_loaded("Cabin", Some(id))),
            (cabin.clone(), cabin)
        );
        // A template named like an id names its own net while the id says
        // otherwise; with no id, the core's spelling of one is taken for it.
        let odd = "net \"NetId(70)\" (not loaded)".to_owned();
        assert_eq!(
            phrases(WireNet::not_loaded("NetId(70)", Some(id))),
            (odd.clone(), odd)
        );
        for spelled in ["NetId(07)", "NetId(+7)", "NetId()", "NetId(7) "] {
            assert!(
                matches!(
                    WireNet::not_loaded(spelled, None),
                    WireNet::NotLoaded { template: Some(_) }
                ),
                "{spelled}"
            );
        }
        // Every other net is named in full each time.
        let loaded = WireNet::Loaded("controls");
        assert_eq!(phrases(loaded).1, "net \"controls\"");
    }

    fn refusal(net: &str, place: Option<&str>, why: EncapsulatedRefusal) -> NetError {
        NetError::EncapsulatedNet {
            net: net.into(),
            place: place.map(str::to_owned),
            act: "add tokens to",
            why,
        }
    }

    /// The bare post as the loaded net `controls`, a `Cabin` inside it.
    fn reached(controls: &Net, cabin: &Net) -> Reached {
        Reached {
            net: Named::new(cabin, None),
            around: Some(Named::new(controls, Some("controls"))),
        }
    }

    #[test]
    fn a_refusal_names_its_nets_as_the_wire_does_in_both_wrappings() {
        let (controls, cabin) = (post(None), post(Some("Cabin")));
        let reached = reached(&controls, &cabin);
        let around = EncapsulatedRefusal::Around {
            net: format!("{:?}", controls.id()),
        };
        let cabin_id = cabin.id();
        for (why, said) in [
            (
                EncapsulatedRefusal::NotAPort,
                format!(
                    "cannot add tokens to \"Ledger\" from outside net \"Cabin\" (nested_id \
                     {cabin_id}), which is encapsulated: from outside it, tokens are written only at \
                     its ports, and \"Ledger\" is not one. Mark the place as a port, start the \
                     net with the token in its definition, or declare the net exposed"
                ),
            ),
            (
                around,
                format!(
                    "cannot add tokens to \"Ledger\" of net \"Cabin\" (nested_id {cabin_id}): the \
                     net is inside net \"controls\", which is encapsulated, so from outside net \
                     \"controls\" nothing inside it is written. Put the token at a port of net \
                     \"controls\" and let one of its transitions carry it in, or declare net \
                     \"controls\" exposed"
                ),
            ),
        ] {
            let error = refusal("Cabin", Some("Ledger"), why);
            assert_eq!(
                encapsulated_message(CoreError::Net(&error), &reached).as_deref(),
                Some(&said[..])
            );
            let error = CommandError::Net(error);
            assert_eq!(
                encapsulated_message(CoreError::Command(&error), &reached).as_deref(),
                Some(&said[..])
            );
        }
    }

    #[test]
    fn a_refusal_keeps_the_core_s_message_unless_it_names_the_nets_expected() {
        let (controls, cabin) = (post(None), post(Some("Cabin")));
        let reached = reached(&controls, &cabin);
        let around = |net: &str| EncapsulatedRefusal::Around { net: net.into() };
        let controls_id = format!("{:?}", controls.id());
        for (error, why) in [
            (
                refusal("Galley", Some("Ledger"), EncapsulatedRefusal::NotAPort),
                "another net written to",
            ),
            (
                refusal(&controls_id, Some("Ledger"), EncapsulatedRefusal::NotAPort),
                "the net around as the net written to",
            ),
            (
                refusal("Cabin", Some("Ledger"), around("Cabin")),
                "the net written to as the net around",
            ),
            (
                refusal("Cabin", None, around(&controls_id)),
                "an import, which no request makes",
            ),
            (
                refusal("Cabin", Some("Ledger"), EncapsulatedRefusal::Undeclared),
                "a function's",
            ),
            (
                refusal("Cabin", Some("Ledger"), EncapsulatedRefusal::Deeper),
                "a function's",
            ),
            (NetError::NoSuchParam { name: "x".into() }, "not a refusal"),
        ] {
            assert_eq!(
                encapsulated_message(CoreError::Net(&error), &reached),
                None,
                "{why}"
            );
        }
        let alone = Reached {
            net: Named::new(&cabin, None),
            around: None,
        };
        let error = refusal("Cabin", Some("Ledger"), around(&controls_id));
        assert_eq!(
            encapsulated_message(CoreError::Net(&error), &alone),
            None,
            "no encapsulated net around"
        );
    }

    #[test]
    fn net_no_such_place() {
        assert_eq!(
            net(NetError::NoSuchPlace { place: place(9) }),
            ErrorCode::UnknownPlace
        );
    }

    #[test]
    fn net_no_such_transition() {
        let transition: TransitionId = serde_json::from_value(json!(9)).unwrap();
        assert_eq!(
            net(NetError::UnknownTransition { transition }),
            ErrorCode::UnknownTransition
        );
    }

    #[test]
    fn net_no_such_token() {
        let mut n = sample();
        let token = serde_json::from_value::<TokenId>(json!(5)).unwrap();
        let e = n.remove(place(0), token).unwrap_err();
        assert_eq!(net(e), ErrorCode::UnknownToken);
    }

    #[test]
    fn net_no_such_param() {
        let e = NetError::NoSuchParam { name: "x".into() };
        assert_eq!(net(e), ErrorCode::Unsupported);
    }

    /// The refusals to move a clock: of the real clock, of a clock that
    /// stands still with something due first, and of what the request got
    /// wrong.
    #[test]
    fn the_refusals_of_a_clock_map_to_their_own_codes() {
        use petritype::{Clock, ExternalState, Guard, Lent, TakeArc};
        use std::time::{Duration, SystemTime};

        let mut real = sample();
        assert_eq!(
            net(real.advance().unwrap_err()),
            ErrorCode::ClockNotSimulated
        );
        let mut b = NetBuilder::new();
        let lamp = b.place::<u32>("Lamp");
        b.seed(lamp, [1]);
        b.transition(
            "Look",
            (TakeArc::new(lamp).named("lamp"),),
            (),
            |_: Lent<u32>| {},
        )
        .guard(Guard::function("dark", ("lamp",), |_: &u32| false))
        .reads_external_state(ExternalState::new().recheck_every(Duration::from_secs(1)));
        b.clock(Clock::simulated(
            SystemTime::UNIX_EPOCH + Duration::from_secs(60),
        ));
        let mut still = b.build().unwrap();
        assert_eq!(
            net(still.advance().unwrap_err()),
            ErrorCode::InvalidParams,
            "nothing due"
        );
        assert_eq!(
            net(still.advance_to(SystemTime::UNIX_EPOCH).unwrap_err()),
            ErrorCode::InvalidParams,
            "before the reading"
        );
        assert_eq!(
            net(still.set_clock_rate(-1.0).unwrap_err()),
            ErrorCode::InvalidParams
        );
        let before_1970 = SystemTime::UNIX_EPOCH - Duration::from_millis(1);
        assert_eq!(
            net(still.set_clock(Clock::simulated(before_1970)).unwrap_err()),
            ErrorCode::InvalidParams,
            "a start before 1970"
        );
        assert!(still.fire(None).unwrap().is_none(), "asked");
        assert_eq!(
            net(still.advance_by(Duration::from_secs(2)).unwrap_err()),
            ErrorCode::DueFirst
        );
        // A named fire of a timed transition enabled and not yet due.
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
        let dough = b.place::<u32>("Dough");
        b.seed(dough, [1]);
        let bake = b
            .transition(
                "Bake",
                (TakeArc::new(dough).named("dough"),),
                (),
                |_: Lent<u32>| {},
            )
            .timing(petritype::Timing::after(Duration::from_secs(5)))
            .id();
        let mut bakery = b.build().unwrap();
        assert_eq!(net(bakery.fire(bake).unwrap_err()), ErrorCode::NotDue);
    }

    #[test]
    fn anything_else_is_internal() {
        let mut n = sample();
        let unknown = serde_json::from_value::<TransitionId>(json!(0)).unwrap();
        // No transitions at all, so firing one is an UnknownTransition; a
        // not-enabled transition is the "anything else" case.
        assert_eq!(
            net(n.fire(unknown).unwrap_err()),
            ErrorCode::UnknownTransition
        );
        let e = NetError::NoClonePlace {
            place: place(0),
            name: "Numbers".into(),
        };
        assert_eq!(net(e), ErrorCode::Internal);
        let e = CommandError::Net(NetError::NoClonePlace {
            place: place(0),
            name: "Numbers".into(),
        });
        assert_eq!(command(e), ErrorCode::Internal);
    }

    fn query(
        filter: Option<serde_json::Value>,
        places: Option<serde_json::Value>,
        prefix: Option<serde_json::Value>,
    ) -> Result<Option<petritype::Query>, FilterError> {
        crate::translate::query(filter.as_ref(), places.as_ref(), prefix.as_ref(), &sample())
    }

    fn filter(value: serde_json::Value) -> Result<Option<petritype::Query>, FilterError> {
        query(Some(value), None, None)
    }

    #[test]
    fn a_filter_of_the_wrong_shape_is_invalid_params() {
        assert!(filter(json!({"function": "equal", "key": "n", "value": 1})).is_ok());
        assert!(filter(json!({"function": "at_most", "key": "n", "parameter": "limit"})).is_ok());
        assert_eq!(query(None, None, None), Ok(None), "nothing asked");
        for (shape, why) in [
            (json!([1]), "not an object"),
            (json!({"key": "n", "values": [1]}), "no function"),
            (
                json!({"function": "equal", "key": "n"}),
                "neither value nor parameter",
            ),
            (
                json!({"function": "equal", "key": "n", "value": 1, "parameter": "limit"}),
                "both value and parameter",
            ),
            (
                json!({"function": "one_of", "key": "n", "values": []}),
                "no values",
            ),
            (
                json!({"function": "equal", "key": "n", "value": [1]}),
                "a list for a value",
            ),
            (json!({"function": "equal", "value": 1}), "no key"),
            (
                json!({"function": "equal", "key": "n", "value": 1, "where": []}),
                "a member a comparison has not",
            ),
            (
                json!({"function": "even_n"}),
                "a function the runner does not have",
            ),
            (
                json!({"function": "two_largest", "over": "all"}),
                "a filter over all",
            ),
            (
                json!({"function": "equal_to_input", "key": "n", "input": "Numbers",
                       "input_key": "n"}),
                "a designer's filter with members, as the former equal_to_input is read",
            ),
            (
                json!({"function": "all_of", "filters": [
                    {"function": "present", "key": "n"},
                    {"function": "even_n"}]}),
                "a function the runner does not have inside all_of",
            ),
            (
                json!({"function": "all_of", "filters": [
                    {"function": "two_largest", "over": "all"}]}),
                "a filter over all inside all_of",
            ),
        ] {
            let error = filter(shape).expect_err(why);
            assert!(matches!(error, FilterError::Shape(_)), "{why}: {error}");
            assert_eq!(
                code_of(CoreError::Filter(&error)),
                ErrorCode::InvalidParams,
                "{why}"
            );
        }
        for (error, why) in [
            (
                query(None, Some(json!("Numbers")), None),
                "places not a list",
            ),
            (query(None, None, Some(json!(3))), "prefix not a string"),
        ] {
            let error = error.expect_err(why);
            assert!(matches!(error, FilterError::Shape(_)), "{why}: {error}");
        }
    }

    /// What a filter asks that a place it covers cannot answer is
    /// `invalid_params`, as a shape is.
    #[test]
    fn a_filter_a_place_cannot_answer_is_invalid_params() {
        for (shape, why) in [
            (
                json!({"function": "equal", "key": "half", "value": 1.5}),
                "equality on a fraction",
            ),
            (
                json!({"function": "less_than", "key": "odd", "value": true}),
                "order on true or false",
            ),
            (
                json!({"function": "equal", "key": "n", "value": "one"}),
                "a value of another kind",
            ),
            (
                json!({"function": "equal", "key": "n", "parameter": "speed"}),
                "a parameter the net does not have",
            ),
            (
                json!({"function": "equal", "key": "n", "parameter": "secret"}),
                "a parameter of another kind",
            ),
        ] {
            let error = filter(shape).expect_err(why);
            assert!(matches!(error, FilterError::Refused(_)), "{why}: {error}");
            assert_eq!(
                code_of(CoreError::Filter(&error)),
                ErrorCode::InvalidParams,
                "{why}"
            );
        }
        // The core's own answer, from a query it is asked: the same code.
        let refused = sample()
            .query_ids(&petritype::Query::from(petritype::Filter::equal("half", 1)))
            .unwrap_err();
        assert_eq!(net(refused), ErrorCode::InvalidParams);
    }

    #[test]
    fn a_query_naming_a_place_the_net_lacks_is_unknown_place() {
        let error = query(None, Some(json!(["Numbers", "Nowhere"])), None).unwrap_err();
        assert_eq!(error, FilterError::UnknownPlace("Nowhere".into()));
        assert_eq!(code_of(CoreError::Filter(&error)), ErrorCode::UnknownPlace);
        // The core's own answer to a place id it does not have, from a
        // query: the same code.
        let error = sample()
            .query_ids(&petritype::Query::new().in_places([place(7)]))
            .unwrap_err();
        assert_eq!(net(error), ErrorCode::UnknownPlace);
    }

    #[test]
    fn load_errors() {
        assert_eq!(
            load(LoadError::InvalidParams("x".into())),
            ErrorCode::InvalidParams
        );
        assert_eq!(load(LoadError::Other("x".into())), ErrorCode::LoadFailed);
        let mut b = NetBuilder::new();
        b.place::<u32>("A");
        b.place::<u32>("A");
        let e = LoadError::from(b.build().unwrap_err());
        assert_eq!(load(e), ErrorCode::LoadFailed);
    }
}
