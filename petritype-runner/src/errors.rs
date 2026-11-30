//! The core's errors mapped onto the protocol's closed set of codes
//! (DESIGN §19.3.7): one function, a test per arm; and the message of a
//! refusal of the rule of closed nets, with each net named as the wire
//! names it.

use std::fmt;

use petritype::{ClosedRefusal, CommandError, Net, NetError, NetId, PressError};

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
/// the error's `Display`, but for a refusal of the rule of closed nets
/// ([`closed_message`]).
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
            // `unsupported` until 2026-10-09, when the shared transcript
            // `05_nested_nets.json` pinned `invalid_params`.
            CommandError::NoSuchParamName { .. } => ErrorCode::InvalidParams,
            // A parameter type with no wire name cannot cross the wire at
            // all: this runtime cannot do it.
            CommandError::ParamNotSerializable { .. } => ErrorCode::Unsupported,
            // The value is a request parameter that did not decode, not a
            // token: `invalid_params`.
            CommandError::InvalidParam { .. } => ErrorCode::InvalidParams,
            _ => ErrorCode::Internal,
        },
        CoreError::Net(error) => match error {
            // Also a filter whose `places` names a place the net does not
            // have, from `Net::query` and `Net::query_ids` (PROTOCOL.md
            // §13.2).
            NetError::NoSuchPlace { .. } => ErrorCode::UnknownPlace,
            NetError::NoSuchTransition { .. } => ErrorCode::UnknownTransition,
            NetError::NoSuchToken { .. } => ErrorCode::UnknownToken,
            NetError::NoSuchParam { .. } => ErrorCode::Unsupported,
            // A write the rule of closed nets refuses (PROTOCOL.md §3,
            // since 2026-11-23): an `inject` outside the ports of a closed
            // net, at the top level or by path, or, since 2026-11-28, at any
            // place of a net inside a closed net. Every `why` is the one
            // code.
            NetError::ClosedNet { .. } => ErrorCode::ClosedNet,
            _ => ErrorCode::Internal,
        },
        CoreError::Load(error) => match error {
            LoadError::InvalidParams(_) => ErrorCode::InvalidParams,
            LoadError::Build(_) | LoadError::Other(_) => ErrorCode::LoadFailed,
        },
        CoreError::Filter(error) => match error {
            // A clause with neither `values` nor `param`, a field a filter
            // does not have, a value that is not a string, an integer or a
            // boolean: the request's parameters are wrong.
            FilterError::Shape(_) => ErrorCode::InvalidParams,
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
            // The handler ran and could not do it: the net's own failure,
            // as a handler that raises is in Python.
            _ => ErrorCode::Internal,
        },
    }
}

/// How the runner's text names a net (since 2026-11-30): the loaded net by
/// the name `load` gave it, `net "controls"`; an inner net by its template
/// and nested id, `net "Cabin" (nested_id 17)`, or by its nested id alone
/// when no template built it, `the net with nested_id 17`; and a net that
/// is not loaded, one a body built itself, say, `net "Cabin" (not loaded)`,
/// or `a net that is not loaded`. The core names a net with no template by
/// its id's `Debug` form, `NetId(17)`, which the wire spells nowhere else.
#[derive(Debug)]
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
#[derive(Debug)]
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
            core: template.map_or_else(|| format!("{:?}", net.id()), str::to_owned),
            wire: match loaded {
                Some(name) => WireNet::Loaded(name),
                None => WireNet::Inner {
                    template: template.map(str::to_owned),
                    nested_id: net.id(),
                },
            },
        }
    }
}

/// The nets a refusal of a request's write can name: the net written to,
/// and the nearest closed net around it, if there is one.
#[derive(Debug)]
pub(crate) struct Reached {
    pub(crate) net: Named,
    pub(crate) around: Option<Named>,
}

/// The message of a [`NetError::ClosedNet`] that a request's write met,
/// the core's ([`NetError::message_naming`]) with each net named as the
/// wire names it ([`WireNet`]).
///
/// A net is renamed only when it is the one `reached` expects there, under
/// the core's name for it: the net written to for the refused net, and the
/// nearest closed net around it for the net of [`ClosedRefusal::Around`].
/// So a template that looks like an id names its own net. `None`, the
/// message staying the core's, for any other error, for a name that is not
/// the expected net's, and for a refusal no request meets: an import, and a
/// body's ([`ClosedRefusal::Undeclared`], [`ClosedRefusal::Deeper`]).
pub(crate) fn closed_message(error: CoreError<'_>, reached: &Reached) -> Option<String> {
    let (CoreError::Net(error) | CoreError::Command(CommandError::Net(error))) = error else {
        return None;
    };
    let NetError::ClosedNet {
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
        ClosedRefusal::NotAPort => None,
        ClosedRefusal::Around { net: around } => Some(wire(around, reached.around.as_ref())?),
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

    #[test]
    fn press_errors_map_to_unknown_control_invalid_params_and_internal() {
        use petritype::control::{Control, Pressed, Value};
        let mut b = NetBuilder::new();
        b.control(Control::button("no", "No", |_, _| Err("no".into())));
        b.control(Control::button("yes", "Yes", |_, _| Ok(Pressed::Applied)));
        let mut net = b.build().unwrap();
        let mut code = |name: &str, value: Value| press(net.press(name, value).unwrap_err());
        assert_eq!(code("maybe", Value::None), ErrorCode::UnknownControl);
        assert_eq!(code("yes", Value::Bool(true)), ErrorCode::InvalidParams);
        assert_eq!(code("no", Value::None), ErrorCode::Internal);
    }

    /// A net with one serializable place, its port, one plain place and one
    /// serializable parameter, for errors produced the honest way.
    fn sample() -> Net {
        #[derive(Clone, serde::Serialize, serde::Deserialize)]
        struct Limit(u32);
        let mut b = NetBuilder::new();
        let numbers = b.place::<u32>("Numbers");
        b.place::<String>("Notes");
        b.serializable(numbers);
        b.port(numbers);
        b.param(Limit(1));
        b.serializable_param::<Limit>("limit");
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
        let e = apply(JsonCommand::Enable {
            transition: "Nope".into(),
        });
        assert_eq!(command(e), ErrorCode::UnknownTransition);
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
            b.param(Size(1));
            b.serializable_param::<Size>("size");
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
        yard().apply_json(JsonCommand::Extend {
            place: "Yard".into(),
            tokens: vec![saved],
        })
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
                json!({"template": "Box", "marking": {}, "enabled": {"Pack": true}}),
                "an unknown inner transition",
            ),
        ] {
            let e = inject_net(saved).expect_err(why);
            assert!(matches!(e, CommandError::InvalidToken { .. }), "{why}: {e}");
            assert_eq!(command(e), ErrorCode::InvalidToken, "{why}");
        }
    }

    #[test]
    fn param_not_serializable_is_unsupported() {
        let e = CommandError::ParamNotSerializable { type_name: "Limit" };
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
    fn a_write_outside_the_ports_of_a_closed_net_is_closed_net() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let ledger = b.place::<u32>("Ledger");
        b.serializable(inbox);
        b.serializable(ledger);
        b.port(inbox);
        let mut closed = b.build().unwrap();
        let e = closed
            .apply_json(JsonCommand::Extend {
                place: "Ledger".into(),
                tokens: vec![json!(1)],
            })
            .unwrap_err();
        assert!(matches!(e, CommandError::Net(NetError::ClosedNet { .. })));
        assert_eq!(command(e), ErrorCode::ClosedNet);
        assert_eq!(ErrorCode::ClosedNet.as_str(), "closed_net");
    }

    /// A closed post, `Inbox` its port and `Ledger` not, built by the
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
            CommandError::Net(NetError::ClosedNet { net, .. }) => net,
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

    fn refusal(net: &str, place: Option<&str>, why: ClosedRefusal) -> NetError {
        NetError::ClosedNet {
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
        let around = ClosedRefusal::Around {
            net: format!("{:?}", controls.id()),
        };
        let cabin_id = cabin.id();
        for (why, said) in [
            (
                ClosedRefusal::NotAPort,
                format!(
                    "cannot add tokens to \"Ledger\" from outside net \"Cabin\" (nested_id \
                     {cabin_id}), which is closed: from outside it, tokens are written only at \
                     its ports, and \"Ledger\" is not one. Mark the place as a port, start the \
                     net with the token in its definition, or declare the net open"
                ),
            ),
            (
                around,
                format!(
                    "cannot add tokens to \"Ledger\" of net \"Cabin\" (nested_id {cabin_id}): the \
                     net is inside net \"controls\", which is closed, so from outside net \
                     \"controls\" nothing inside it is written. Put the token at a port of net \
                     \"controls\" and let one of its transitions carry it in, or declare net \
                     \"controls\" open"
                ),
            ),
        ] {
            let error = refusal("Cabin", Some("Ledger"), why);
            assert_eq!(
                closed_message(CoreError::Net(&error), &reached).as_deref(),
                Some(&said[..])
            );
            let error = CommandError::Net(error);
            assert_eq!(
                closed_message(CoreError::Command(&error), &reached).as_deref(),
                Some(&said[..])
            );
        }
    }

    #[test]
    fn a_refusal_keeps_the_core_s_message_unless_it_names_the_nets_expected() {
        let (controls, cabin) = (post(None), post(Some("Cabin")));
        let reached = reached(&controls, &cabin);
        let around = |net: &str| ClosedRefusal::Around { net: net.into() };
        let controls_id = format!("{:?}", controls.id());
        for (error, why) in [
            (
                refusal("Galley", Some("Ledger"), ClosedRefusal::NotAPort),
                "another net written to",
            ),
            (
                refusal(&controls_id, Some("Ledger"), ClosedRefusal::NotAPort),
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
                refusal("Cabin", Some("Ledger"), ClosedRefusal::Undeclared),
                "a body's",
            ),
            (
                refusal("Cabin", Some("Ledger"), ClosedRefusal::Deeper),
                "a body's",
            ),
            (NetError::NoSuchParam { type_name: "X" }, "not a refusal"),
        ] {
            assert_eq!(
                closed_message(CoreError::Net(&error), &reached),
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
            closed_message(CoreError::Net(&error), &alone),
            None,
            "no closed net around"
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
            net(NetError::NoSuchTransition { transition }),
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
        let e = NetError::NoSuchParam { type_name: "X" };
        assert_eq!(net(e), ErrorCode::Unsupported);
    }

    #[test]
    fn anything_else_is_internal() {
        let mut n = sample();
        let unknown = serde_json::from_value::<TransitionId>(json!(0)).unwrap();
        // No transitions at all, so launching one is a NoSuchTransition; a
        // not-fireable transition is the "anything else" case.
        assert_eq!(
            net(n.launch(unknown).unwrap_err()),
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

    fn filter(value: serde_json::Value) -> Result<petritype::Filter, FilterError> {
        crate::translate::filter(&value, &sample())
    }

    #[test]
    fn a_filter_of_the_wrong_shape_is_invalid_params() {
        assert!(filter(json!({"clauses": [{"key": "n", "values": [1]}]})).is_ok());
        for (shape, why) in [
            (json!([1]), "not an object"),
            (
                json!({"clauses": [{"key": "n"}]}),
                "neither values nor param",
            ),
            (
                json!({"clauses": [{"key": "n", "values": [1], "param": "limit"}]}),
                "both values and param",
            ),
            (
                json!({"clauses": [{"key": "n", "values": []}]}),
                "no values",
            ),
            (
                json!({"clauses": [{"key": "n", "values": [1.5]}]}),
                "a float",
            ),
            (json!({"clauses": [{"values": [1]}]}), "no key"),
            (json!({"clauses": {"key": "n"}}), "clauses not a list"),
            (json!({"places": "Numbers"}), "places not a list"),
            (json!({"prefix": 3}), "prefix not a string"),
            (json!({"where": []}), "a field a filter has not"),
        ] {
            let error = filter(shape).expect_err(why);
            assert!(matches!(error, FilterError::Shape(_)), "{why}: {error}");
            assert_eq!(
                code_of(CoreError::Filter(&error)),
                ErrorCode::InvalidParams,
                "{why}"
            );
        }
    }

    #[test]
    fn a_filter_naming_a_place_the_net_lacks_is_unknown_place() {
        let error = filter(json!({"places": ["Numbers", "Nowhere"]})).unwrap_err();
        assert_eq!(error, FilterError::UnknownPlace("Nowhere".into()));
        assert_eq!(code_of(CoreError::Filter(&error)), ErrorCode::UnknownPlace);
        // The core's own answer to a place id it does not have, from a
        // query: the same code.
        let error = sample()
            .query_ids(&petritype::Filter::new().in_places([place(7)]))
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
