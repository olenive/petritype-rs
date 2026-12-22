//! Which method a request names, when it is answered, and the handler that
//! answers it.

use petritype::JsonCommand;
use serde_json::{Value, json};

use crate::projection::Projection;
use crate::protocol::{DistinctResult, ErrorCode, LogEntry, PlaceName, PlaceTokens, Request};
use crate::time::{iso8601, parse_iso8601};
use crate::translate;

use super::address::Target;
use super::args::{
    Args, filter_error, not_place_names, optional, page_limit, port_arg, string_arg, u64_arg,
    usize_arg,
};
use super::placed;
use super::reads::page;
use super::{LOG_CAPACITY, Outgoing, Owner, RpcError, path_text, respond, respond_error};

/// A method of protocol version 4, read off a request by its wire name.
///
/// Each question the owner asks of a method is a `match` over every method,
/// so a new one is placed in each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Method {
    Describe,
    Load,
    GetState,
    GetPlaceTokens,
    GetToken,
    Fire,
    Step,
    Launch,
    Cancel,
    Start,
    Stop,
    Reset,
    Inject,
    SwitchOn,
    SwitchOff,
    SetParam,
    GetLog,
    Query,
    Distinct,
    SetFilter,
    Press,
    Advance,
    SetClockRate,
    Shutdown,
}

impl Method {
    /// The method of protocol version 4 named `name`, or `None` for a name
    /// it does not have.
    fn parse(name: &str) -> Option<Method> {
        Some(match name {
            "describe" => Method::Describe,
            "load" => Method::Load,
            "get_state" => Method::GetState,
            "get_place_tokens" => Method::GetPlaceTokens,
            "get_token" => Method::GetToken,
            "fire" => Method::Fire,
            "step" => Method::Step,
            "launch" => Method::Launch,
            "cancel" => Method::Cancel,
            "start" => Method::Start,
            "stop" => Method::Stop,
            "reset" => Method::Reset,
            "inject" => Method::Inject,
            "switch_on" => Method::SwitchOn,
            "switch_off" => Method::SwitchOff,
            "set_param" => Method::SetParam,
            "get_log" => Method::GetLog,
            "query" => Method::Query,
            "distinct" => Method::Distinct,
            "set_filter" => Method::SetFilter,
            "press" => Method::Press,
            "advance" => Method::Advance,
            "set_clock_rate" => Method::SetClockRate,
            "shutdown" => Method::Shutdown,
            _ => return None,
        })
    }

    /// Its name on the wire.
    pub(super) fn name(self) -> &'static str {
        match self {
            Method::Describe => "describe",
            Method::Load => "load",
            Method::GetState => "get_state",
            Method::GetPlaceTokens => "get_place_tokens",
            Method::GetToken => "get_token",
            Method::Fire => "fire",
            Method::Step => "step",
            Method::Launch => "launch",
            Method::Cancel => "cancel",
            Method::Start => "start",
            Method::Stop => "stop",
            Method::Reset => "reset",
            Method::Inject => "inject",
            Method::SwitchOn => "switch_on",
            Method::SwitchOff => "switch_off",
            Method::SetParam => "set_param",
            Method::GetLog => "get_log",
            Method::Query => "query",
            Method::Distinct => "distinct",
            Method::SetFilter => "set_filter",
            Method::Press => "press",
            Method::Advance => "advance",
            Method::SetClockRate => "set_clock_rate",
            Method::Shutdown => "shutdown",
        }
    }

    /// Whether it is a read that a `path` or a `nested_id` may point at an
    /// inner net (PROTOCOL.md §12.3), which reaches a net a firing in
    /// flight holds by its `nested_id`. `inject` and `set_filter` take one
    /// too, but are not reads: one changes the net it names, the other the
    /// connection's view of it, which reaches a held net as a read does
    /// ([`reaches_held`](Method::reaches_held)).
    pub(super) fn is_addressed_read(self) -> bool {
        match self {
            Method::GetState
            | Method::GetPlaceTokens
            | Method::GetToken
            | Method::GetLog
            | Method::Query
            | Method::Distinct => true,
            Method::Describe
            | Method::Load
            | Method::Fire
            | Method::Step
            | Method::Launch
            | Method::Cancel
            | Method::Start
            | Method::Stop
            | Method::Reset
            | Method::Inject
            | Method::SwitchOn
            | Method::SwitchOff
            | Method::SetParam
            | Method::SetFilter
            | Method::Press
            | Method::Advance
            | Method::SetClockRate
            | Method::Shutdown => false,
        }
    }

    /// Whether it is served on a net a firing holds, as
    /// [`Net::net_held_by`](petritype::Net::net_held_by) says (PROTOCOL.md
    /// §12.3): a read, and `set_filter`, which changes only the
    /// connection's view of the net. Any other method addressed into a held
    /// net, which would change it, is refused with `held_by_firing`.
    fn reaches_held(self) -> bool {
        self.is_addressed_read() || self == Method::SetFilter
    }

    /// How a refusal names a request of this method that would change a net.
    pub(super) fn act(self) -> &'static str {
        match self {
            Method::Inject => "an inject",
            Method::Launch => "a launch",
            Method::Cancel => "a cancel",
            other => other.name(),
        }
    }

    /// Whether it acts on the outer net alone (PROTOCOL.md §12.3): a `path`
    /// or a `nested_id` on it is `invalid_params`. An inner net's switches
    /// and parameters are its template's, or an outer transition function's
    /// to set. A `launch` takes one, as `inject` does: a reservation in a
    /// net inside is launched by the program or the wire, since a control
    /// acts on the loaded net alone, and so does a `cancel`. The clock is
    /// the loaded net's, which every net inside goes by.
    fn is_outer_only(self) -> bool {
        match self {
            Method::Fire
            | Method::Step
            | Method::Start
            | Method::Stop
            | Method::Reset
            | Method::SwitchOn
            | Method::SwitchOff
            | Method::SetParam
            | Method::Press
            | Method::Advance
            | Method::SetClockRate => true,
            Method::Describe
            | Method::Load
            | Method::GetState
            | Method::GetPlaceTokens
            | Method::GetToken
            | Method::Inject
            | Method::Launch
            | Method::Cancel
            | Method::GetLog
            | Method::Query
            | Method::Distinct
            | Method::SetFilter
            | Method::Shutdown => false,
        }
    }

    /// Whether a hosted owner answers it ([`Owner::hosted`]): `describe` and
    /// the reads do. The net is the host program's to load, fire and change,
    /// so every other method is `unsupported` there. `set_filter` is among
    /// the refused: the projection it sets is one connection's, and a hosted
    /// net may be read over several at once.
    fn is_served_when_hosted(self) -> bool {
        match self {
            Method::Describe
            | Method::GetState
            | Method::GetPlaceTokens
            | Method::GetToken
            | Method::GetLog
            | Method::Query
            | Method::Distinct => true,
            Method::Load
            | Method::Fire
            | Method::Step
            | Method::Launch
            | Method::Cancel
            | Method::Start
            | Method::Stop
            | Method::Reset
            | Method::Inject
            | Method::SwitchOn
            | Method::SwitchOff
            | Method::SetParam
            | Method::SetFilter
            | Method::Press
            | Method::Advance
            | Method::SetClockRate
            | Method::Shutdown => false,
        }
    }
}

impl Owner {
    /// Handles one request at once (PROTOCOL.md §12.3): a read addressed
    /// into a net a firing in flight holds is answered with the net as it
    /// stands, which is as it was at that launch, and says who holds it.
    pub(super) fn request(&mut self, request: Request, out: &mut Vec<Outgoing>) {
        self.serve(request, out);
    }

    /// Answers one request.
    fn serve(&mut self, request: Request, out: &mut Vec<Outgoing>) {
        let Request { id, method, params } = request;
        let Some(known) = Method::parse(&method) else {
            respond_error(
                out,
                &id,
                RpcError::new(
                    ErrorCode::UnknownMethod,
                    format!("no such method: {method:?}"),
                ),
            );
            return;
        };
        // `null` params are `{}`, as an absent `params` is (PROTOCOL.md §2).
        let args = match params {
            Value::Object(args) => args,
            Value::Null => Args::new(),
            _ => {
                respond_error(
                    out,
                    &id,
                    RpcError::new(ErrorCode::InvalidParams, "params must be an object"),
                );
                return;
            }
        };
        match known {
            _ if self.hosted && !known.is_served_when_hosted() => respond_error(
                out,
                &id,
                RpcError::new(
                    ErrorCode::Unsupported,
                    format!(
                        "the host program owns this net: it is read over the wire, and {method} is not served"
                    ),
                ),
            ),
            Method::Describe => respond(out, &id, self.describe()),
            Method::Shutdown => {
                respond(out, &id, json!({"status": "ok"}));
                out.push(Outgoing::Exit);
            }
            Method::Load => self.load(&id, &args, out),
            _ if self.loaded.is_none() => respond_error(
                out,
                &id,
                RpcError::new(ErrorCode::NotLoaded, format!("{method} needs a loaded net")),
            ),
            _ if known.is_outer_only()
                && (optional(&args, "path").is_some()
                    || optional(&args, "nested_id").is_some()) =>
            {
                respond_error(
                    out,
                    &id,
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        format!(
                            "{method} acts on the outer net only (PROTOCOL.md §12.3): \
                         it takes no path or nested_id"
                        ),
                    ),
                );
            }
            Method::Reset => self.reset(&id, out),
            _ => {
                if let Err(error) = self.serve_loaded(&id, known, &args, out) {
                    self.tell_keys_beside(out);
                    respond_error(out, &id, error);
                }
            }
        }
    }

    fn serve_loaded(
        &mut self,
        id: &str,
        method: Method,
        args: &Args,
        out: &mut Vec<Outgoing>,
    ) -> Result<(), RpcError> {
        match method {
            Method::GetState => {
                let limit = page_limit(args, "token_limit")?;
                let target = self.target(args, method)?;
                // One piece of work for the tree: each designer's function
                // is asked once in telling it.
                let _work = self.loaded_ref().net.piece_of_work();
                let state = self.state(&target, limit)?;
                respond(out, id, state);
            }
            Method::GetPlaceTokens => {
                let place = string_arg(args, "place")?;
                let port = port_arg(args)?;
                let offset = usize_arg(args, "offset")?.unwrap_or(0);
                let limit = page_limit(args, "limit")?;
                let target = self.target(args, method)?;
                let view = self.view(&target)?;
                let place_id = view.place(place, port)?;
                // Under the connection's filter the page is of the tokens it
                // keeps, and `has_more` is relative to them (§13.4). A port
                // is read in its subnet, under the subnet's filter (§12.7),
                // and answered with the version of the net addressed.
                let (count, matching, tokens) = match view.port(place_id) {
                    Some(port) => port.page(offset, limit),
                    None => page(
                        view.net,
                        &view.path,
                        place_id,
                        place,
                        view.projection,
                        (offset, limit),
                        view.held(place_id),
                    ),
                };
                let (path, nested_id) = view.address();
                let page = PlaceTokens {
                    place: place.to_owned(),
                    port: port.map(str::to_owned),
                    marking_version: view.marking_version,
                    count,
                    matching,
                    offset,
                    limit,
                    has_more: offset.saturating_add(tokens.len()) < matching.unwrap_or(count),
                    tokens,
                    path,
                    nested_id,
                };
                respond(out, id, page);
            }
            Method::Query => self.query(id, args, out)?,
            Method::Distinct => {
                let key = string_arg(args, "key")?.to_owned();
                let target = self.target(args, method)?;
                let view = self.view(&target)?;
                // A place by its name, a port by {"place", "port"} (§12.7).
                let places = match optional(args, "places") {
                    None => None,
                    Some(Value::Array(names)) => {
                        let names: Vec<PlaceName> = names
                            .iter()
                            .map(PlaceName::parse)
                            .collect::<Result<_, _>>()
                            .map_err(|why| {
                                RpcError::new(
                                    ErrorCode::InvalidParams,
                                    format!("in \"places\", {why}"),
                                )
                            })?;
                        Some(translate::place_ids(&names, view.net).map_err(filter_error)?)
                    }
                    Some(_) => return Err(not_place_names()),
                };
                let values = view.net.distinct_values(&key, places.as_deref());
                respond(
                    out,
                    id,
                    DistinctResult {
                        marking_version: view.marking_version,
                        key,
                        values,
                    },
                );
            }
            Method::SetFilter => {
                let target = self.target(args, method)?;
                let asked = ["filter", "places", "prefix"].map(|key| optional(args, key));
                let projection = if asked.iter().all(Option::is_none) {
                    None
                } else {
                    let view = self.view(&target)?;
                    let [filter, places, prefix] = asked;
                    translate::query(filter, places, prefix, view.net)
                        .map_err(filter_error)?
                        .map(|query| Projection::new(query, view.net))
                };
                // The observer that reads each token at its event judges it
                // by the same query (`placed`).
                let query = projection
                    .as_ref()
                    .map(|projection| projection.query.clone());
                let version = match &target {
                    Target::Outer => {
                        let loaded = self.loaded_mut();
                        placed::set_query(&loaded.placed, loaded.net.id(), query);
                        loaded.projection = projection;
                        self.marking_version
                    }
                    Target::Inner(found) => {
                        let loaded = self.loaded_mut();
                        let inner = loaded.inner.get_mut(&found.nested_id).ok_or_else(|| {
                            RpcError::new(
                                ErrorCode::UnknownNet,
                                format!("no live inner net at {}", path_text(&found.path)),
                            )
                        })?;
                        inner.projection = projection;
                        let version = inner.marking_version;
                        placed::set_query(&loaded.placed, found.nested_id, query);
                        version
                    }
                };
                respond(out, id, json!({ "marking_version": version }));
            }
            Method::GetToken => {
                let token = string_arg(args, "id")?;
                let target = self.target(args, method)?;
                let value = self.token(&target, token)?;
                respond(out, id, value);
            }
            Method::GetLog => {
                let after = u64_arg(args, "after")?.unwrap_or(0);
                let limit = u64_arg(args, "limit")?
                    .unwrap_or(LOG_CAPACITY as u64)
                    .clamp(1, LOG_CAPACITY as u64) as usize;
                // One ring for the process (PROTOCOL.md §8): an inner net's
                // entries, and its own inner nets', are those whose chain
                // holds it.
                let within = match self.target(args, method)? {
                    Target::Outer => None,
                    Target::Inner(found) => Some(found.nested_id),
                };
                let entries: Vec<&LogEntry> = self
                    .loaded_ref()
                    .log
                    .iter()
                    .filter(|logged| logged.entry.seq > after)
                    .filter(|logged| within.is_none_or(|id| logged.chain.contains(&id)))
                    .take(limit)
                    .map(|logged| &logged.entry)
                    .collect();
                respond(out, id, json!({ "entries": entries }));
            }
            Method::Fire => self.fire(id, args, out)?,
            Method::Step => self.step(id, args, out)?,
            Method::Launch => self.launch_request(id, args, out)?,
            Method::Cancel => self.cancel_request(id, args, out)?,
            Method::Start => {
                // The instant the run goes to, on the loaded net's clock: no
                // earlier than its reading (§6.3).
                let until = match optional(args, "until") {
                    None => None,
                    Some(until) => {
                        let until = until.as_str().and_then(parse_iso8601).ok_or_else(|| {
                            RpcError::new(
                                ErrorCode::InvalidParams,
                                "\"until\" is an instant written YYYY-MM-DDTHH:MM:SS.mmmZ",
                            )
                        })?;
                        let now = self.loaded_ref().net.now();
                        if until < now {
                            return Err(RpcError::new(
                                ErrorCode::InvalidParams,
                                format!(
                                    "\"until\" is {}, and the clock reads {} already",
                                    iso8601(until),
                                    iso8601(now)
                                ),
                            ));
                        }
                        Some(until)
                    }
                };
                // Nothing launches while a function the engine abandoned has
                // not returned, in the net or in any net inside it (§6.3): a
                // run is refused for one whose transition is not switched
                // off when its firing fails, and waits for the others.
                if let Some(refused) = self.loaded_ref().net.function_ending_runs() {
                    let refused = petritype::NetError::FunctionStillRunning(refused);
                    return Err(self.loaded_ref().refused(&[], &refused));
                }
                let loaded = self.loaded_mut();
                loaded.running = true;
                loaded.idle = false;
                loaded.until = until;
                loaded.until_turn = None;
                loaded.went_on = false;
                // A failure told before the run started does not stop it,
                // that of a turn of an earlier run included.
                loaded.failed_while_running = None;
                if loaded
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.outcome().is_some())
                {
                    loaded.turn = None;
                }
                respond(
                    out,
                    id,
                    json!({"status": "started", "marking_version": self.marking_version, "running": true}),
                );
            }
            Method::Stop => {
                let loaded = self.loaded_mut();
                loaded.running = false;
                loaded.until = None;
                loaded.until_turn = None;
                loaded.failed_while_running = None;
                respond(
                    out,
                    id,
                    json!({"status": "stopped", "marking_version": self.marking_version, "running": false}),
                );
            }
            Method::Inject => self.inject(id, args, out)?,
            Method::Press => self.press(id, args, out)?,
            Method::Advance => self.advance(id, args, out)?,
            Method::SetClockRate => self.set_clock_rate(id, args, out)?,
            Method::SwitchOn | Method::SwitchOff => {
                let transition = string_arg(args, "transition")?.to_owned();
                self.apply(if method == Method::SwitchOn {
                    JsonCommand::SwitchOn { transition }
                } else {
                    JsonCommand::SwitchOff { transition }
                })?;
                self.tell_now(None, None, out);
                respond(out, id, json!({"marking_version": self.marking_version}));
            }
            Method::SetParam => {
                // A transition's constants are fixed when the net is built
                // (PROTOCOL.md §6.4); a `null` is an absent field (§2).
                if args.get("transition").is_some_and(|named| !named.is_null()) {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "set_param takes no \"transition\": a transition's constant is fixed when the \
                         net is built; a value that changes on a running net is a net parameter",
                    ));
                }
                let param = string_arg(args, "param")?.to_owned();
                let value = args.get("value").cloned().ok_or_else(|| {
                    RpcError::new(ErrorCode::InvalidParams, "set_param needs a \"value\"")
                })?;
                self.apply(JsonCommand::SetParam { param, value })?;
                self.tell_now(None, None, out);
                respond(out, id, json!({"marking_version": self.marking_version}));
            }
            // Answered in `serve`, before a handler is looked for.
            Method::Describe | Method::Load | Method::Reset | Method::Shutdown => {
                return Err(RpcError::new(
                    ErrorCode::Internal,
                    format!("{} has no handler in this runner", method.name()),
                ));
            }
        }
        Ok(())
    }

    /// The net a request of `method` names, with a record made for an inner
    /// one: a net in the marking as it stands, or, by its `nested_id`, a net
    /// a token taken by a firing in flight carries, at any depth (PROTOCOL.md
    /// §12.3). A net a firing holds, a subnet held at one of its ports and
    /// the nets inside it included, is served to a read and a `set_filter`
    /// alone: any other method is refused with `held_by_firing`, right
    /// after the address is resolved, and nothing changes.
    pub(super) fn target(&mut self, args: &Args, method: Method) -> Result<Target, RpcError> {
        let loaded = self.loaded_mut();
        let target = loaded.resolve(args)?;
        if let Target::Inner(found) = &target {
            if !method.reaches_held()
                && let Some(refused) = loaded
                    .held_refusal(method.act(), found)
                    .or_else(|| loaded.port_held_refusal(method.act(), found))
            {
                return Err(refused);
            }
            loaded.know(found);
        }
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every method of protocol version 4.
    const NAMES: [&str; 24] = [
        "describe",
        "load",
        "get_state",
        "get_place_tokens",
        "get_token",
        "fire",
        "step",
        "launch",
        "cancel",
        "start",
        "stop",
        "reset",
        "inject",
        "switch_on",
        "switch_off",
        "set_param",
        "get_log",
        "query",
        "distinct",
        "set_filter",
        "press",
        "advance",
        "set_clock_rate",
        "shutdown",
    ];

    #[test]
    fn a_method_is_known_by_its_wire_name_alone() {
        for name in NAMES {
            let method = Method::parse(name).expect(name);
            assert_eq!(method.name(), name);
        }
        for name in ["", "Describe", "get-state", "getState", " step", "nonsense"] {
            assert_eq!(Method::parse(name), None, "{name:?}");
        }
    }

    /// The methods each question picks, in the order of [`NAMES`].
    #[test]
    fn each_question_about_a_method_picks_its_own_methods() {
        let picked = |question: fn(Method) -> bool| -> Vec<&str> {
            NAMES
                .into_iter()
                .filter(|name| question(Method::parse(name).expect(name)))
                .collect()
        };
        assert_eq!(
            picked(Method::is_addressed_read),
            [
                "get_state",
                "get_place_tokens",
                "get_token",
                "get_log",
                "query",
                "distinct",
            ]
        );
        assert_eq!(
            picked(Method::reaches_held),
            [
                "get_state",
                "get_place_tokens",
                "get_token",
                "get_log",
                "query",
                "distinct",
                "set_filter",
            ]
        );
        assert_eq!(
            picked(Method::is_outer_only),
            [
                "fire",
                "step",
                "start",
                "stop",
                "reset",
                "switch_on",
                "switch_off",
                "set_param",
                "press",
                "advance",
                "set_clock_rate",
            ]
        );
        assert_eq!(
            picked(Method::is_served_when_hosted),
            [
                "describe",
                "get_state",
                "get_place_tokens",
                "get_token",
                "get_log",
                "query",
                "distinct",
            ]
        );
    }
}
