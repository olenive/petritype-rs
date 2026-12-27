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
use super::numbers::Numbered;
use super::placed;
use super::reads::page;
use super::{
    ErrorData, LOG_CAPACITY, Outgoing, Owner, RpcError, path_text, respond, respond_error,
};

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
    RemoveAmount,
    SetAmount,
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
            "remove_amount" => Method::RemoveAmount,
            "set_amount" => Method::SetAmount,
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
            Method::RemoveAmount => "remove_amount",
            Method::SetAmount => "set_amount",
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
            | Method::RemoveAmount
            | Method::SetAmount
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
            Method::RemoveAmount => "a remove_amount",
            Method::SetAmount => "a set_amount",
            Method::Launch => "a launch",
            Method::Cancel => "a cancel",
            Method::SwitchOn => "a switch_on",
            Method::SwitchOff => "a switch_off",
            Method::SetParam => "a set_param",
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
            | Method::RemoveAmount
            | Method::SetAmount
            | Method::Launch
            | Method::Cancel
            | Method::GetLog
            | Method::Query
            | Method::Distinct
            | Method::SetFilter
            | Method::Shutdown => false,
        }
    }

    /// Whether it is a driving request (PROTOCOL.md §6.7): one that changes
    /// the net or whether it runs, which a viewer may number.
    fn is_driving(self) -> bool {
        match self {
            Method::Load
            | Method::Fire
            | Method::Step
            | Method::Launch
            | Method::Cancel
            | Method::Start
            | Method::Stop
            | Method::Reset
            | Method::Inject
            | Method::RemoveAmount
            | Method::SetAmount
            | Method::SwitchOn
            | Method::SwitchOff
            | Method::SetParam
            | Method::Press
            | Method::Advance
            | Method::SetClockRate => true,
            Method::Describe
            | Method::GetState
            | Method::GetPlaceTokens
            | Method::GetToken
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
            | Method::RemoveAmount
            | Method::SetAmount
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

    /// Answers one request. A driving request with a number is judged by it
    /// before anything else it asks, and takes it once it is applied:
    /// answered with a result, now or as its firings end, or with an error
    /// that leaves its change or a launch standing ([`RpcError::applied`]).
    /// A net a host program owns is not driven over the wire, so its owner
    /// looks at no number.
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
        if self.hosted && !known.is_served_when_hosted() {
            let error = RpcError::new(
                ErrorCode::Unsupported,
                format!(
                    "the host program owns this net: it is read over the wire, and {method} is not served"
                ),
            );
            respond_error(out, &id, error);
            return;
        }
        let numbered = match self.judge_number(known, &args) {
            Ok(numbered) => numbered,
            Err(error) => {
                respond_error(out, &id, error);
                return;
            }
        };
        let applied = match known {
            Method::Describe => {
                respond(out, &id, self.describe());
                true
            }
            Method::Shutdown => {
                respond(out, &id, json!({"status": "ok"}));
                out.push(Outgoing::Exit);
                true
            }
            Method::Load => is_applied(self.load(&id, &args, out), &id, out),
            _ if self.loaded.is_none() => {
                let error =
                    RpcError::new(ErrorCode::NotLoaded, format!("{method} needs a loaded net"));
                is_applied(Err(error), &id, out)
            }
            _ if known.is_outer_only()
                && (optional(&args, "path").is_some()
                    || optional(&args, "nested_id").is_some()) =>
            {
                let error = RpcError::new(
                    ErrorCode::InvalidParams,
                    format!(
                        "{method} acts on the outer net only (PROTOCOL.md §12.3): \
                         it takes no path or nested_id"
                    ),
                );
                is_applied(Err(error), &id, out)
            }
            Method::Reset => is_applied(self.reset(&id, out), &id, out),
            _ => match self.serve_loaded(&id, known, &args, out) {
                Ok(()) => true,
                Err(error) => {
                    let applied = error.applied;
                    self.refused(&id, error, out);
                    applied
                }
            },
        };
        if let Some(numbered) = numbered.filter(|_| applied) {
            self.numbers.take(&numbered);
        }
    }

    /// The number a driving request carries (PROTOCOL.md §6.7), `None` for
    /// one with neither param and for any other method, whose params of
    /// those names say nothing. One a request of its viewer applied already
    /// has overtaken is refused `overtaken`, its `data` saying which that is
    /// and whether the net runs.
    fn judge_number<'a>(
        &self,
        method: Method,
        args: &'a Args,
    ) -> Result<Option<Numbered<'a>>, RpcError> {
        if !method.is_driving() {
            return Ok(None);
        }
        let Some(numbered) = Numbered::of(args)? else {
            return Ok(None);
        };
        let last_applied = self.numbers.last_applied(numbered.viewer);
        if numbered.number > last_applied {
            return Ok(Some(numbered));
        }
        let running = self.running();
        Err(RpcError {
            data: Some(Box::new(ErrorData::Overtaken {
                last_applied,
                running: running.is,
                running_stamp: running.stamp,
            })),
            ..RpcError::new(
                ErrorCode::Overtaken,
                format!(
                    "request {} of viewer {:?} is overtaken: its request {last_applied} is \
                     applied already",
                    numbered.number, numbered.viewer
                ),
            )
        })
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
                translate::check_hold_tokens(view.net, &[place_id]).map_err(filter_error)?;
                // Under the connection's filter the page is of the tokens it
                // keeps, and `has_more` is relative to them (§13.4). A port
                // is read in its subnet, under the subnet's filter (§12.7),
                // and answered with the stamp of the net addressed.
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
                let running = self.running();
                let page = PlaceTokens {
                    place: place.to_owned(),
                    port: port.map(str::to_owned),
                    marking_stamp: view.marking_stamp,
                    running: running.is,
                    running_stamp: running.stamp,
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
                        let places = translate::place_ids(&names, view.net);
                        let places = places.map_err(filter_error)?;
                        translate::check_hold_tokens(view.net, &places).map_err(filter_error)?;
                        Some(places)
                    }
                    Some(_) => return Err(not_place_names()),
                };
                let values = view.net.distinct_values(&key, places.as_deref());
                let running = self.running();
                respond(
                    out,
                    id,
                    DistinctResult {
                        marking_stamp: view.marking_stamp,
                        running: running.is,
                        running_stamp: running.stamp,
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
                let stamp = match &target {
                    Target::Outer => {
                        let loaded = self.loaded_mut();
                        placed::set_query(&loaded.placed, loaded.net.id(), query);
                        loaded.projection = projection;
                        self.marking_stamp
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
                        let stamp = inner.marking_stamp;
                        placed::set_query(&loaded.placed, found.nested_id, query);
                        stamp
                    }
                };
                self.respond_with_run(out, id, json!({ "marking_stamp": stamp }));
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
                self.respond_with_run(out, id, json!({ "entries": entries }));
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
                loaded.running.set(true);
                loaded.idle = false;
                loaded.until = until;
                loaded.until_turn = None;
                loaded.over = false;
                loaded.went_on = false;
                // The end of a turn of an earlier run, told while the net
                // did not run, does not stop this one.
                if loaded
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.outcome().is_some())
                {
                    loaded.turn = None;
                }
                self.respond_with_run(
                    out,
                    id,
                    json!({"status": "started", "marking_stamp": self.marking_stamp}),
                );
            }
            Method::Stop => {
                self.halt();
                self.respond_with_run(
                    out,
                    id,
                    json!({"status": "stopped", "marking_stamp": self.marking_stamp}),
                );
            }
            Method::Inject => self.inject(id, args, out)?,
            Method::RemoveAmount | Method::SetAmount => self.write_amount(id, args, method, out)?,
            Method::Press => self.press(id, args, out)?,
            Method::Advance => self.advance(id, args, out)?,
            Method::SetClockRate => self.set_clock_rate(id, args, out)?,
            Method::SwitchOn | Method::SwitchOff => {
                let transition = string_arg(args, "transition")?.to_owned();
                let command = if method == Method::SwitchOn {
                    JsonCommand::SwitchOn { transition }
                } else {
                    JsonCommand::SwitchOff { transition }
                };
                self.apply(method.act(), command, out)?;
                self.respond_with_run(out, id, json!({"marking_stamp": self.marking_stamp}));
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
                let command = JsonCommand::SetParam { param, value };
                self.apply(method.act(), command, out)?;
                self.respond_with_run(out, id, json!({"marking_stamp": self.marking_stamp}));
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
    /// after the address is resolved, and nothing changes. An `inject` is
    /// refused so only once its other faults are looked for
    /// ([`target_and_hold`](Owner::target_and_hold)).
    pub(super) fn target(&mut self, args: &Args, method: Method) -> Result<Target, RpcError> {
        match self.target_and_hold(args, method)? {
            (_, Some(refused)) => Err(refused),
            (target, None) => Ok(target),
        }
    }

    /// [`target`](Owner::target), with the refusal `held_by_firing` that a
    /// firing which holds the net it names gives `method`, for a caller
    /// that has other refusals to look for first.
    pub(super) fn target_and_hold(
        &mut self,
        args: &Args,
        method: Method,
    ) -> Result<(Target, Option<RpcError>), RpcError> {
        let loaded = self.loaded_mut();
        let target = loaded.resolve(args)?;
        if let Target::Inner(found) = &target {
            if !method.reaches_held()
                && let Some(refused) = loaded
                    .held_refusal(method.act(), found)
                    .or_else(|| loaded.port_held_refusal(method.act(), found))
            {
                return Ok((target, Some(refused)));
            }
            loaded.know(found);
        }
        Ok((target, None))
    }
}

/// Writes the error of a request that came to `done`, where it has one:
/// whether the request is applied (PROTOCOL.md §6.7).
fn is_applied(done: Result<(), RpcError>, id: &str, out: &mut Vec<Outgoing>) -> bool {
    match done {
        Ok(()) => true,
        Err(error) => {
            let applied = error.applied;
            respond_error(out, id, error);
            applied
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every method of protocol version 4.
    const NAMES: [&str; 26] = [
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
        "remove_amount",
        "set_amount",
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
            picked(Method::is_driving),
            [
                "load",
                "fire",
                "step",
                "launch",
                "cancel",
                "start",
                "stop",
                "reset",
                "inject",
                "remove_amount",
                "set_amount",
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

    /// `Shelf` keyed by its tokens' size, `Ink` a number, `In -Move-> Out`, inline, and
    /// `Forms -Sign-> Signed`, inline once launched: a run fires `Move`,
    /// reserves `Sign` and idles.
    fn desk(_: &crate::Params) -> Result<petritype::Net, crate::LoadError> {
        use petritype::control::Control;
        use petritype::{Lent, NetBuilder, TakeArc};
        let mut b = NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        let (input, out) = (b.place::<u32>("In"), b.place::<u32>("Out"));
        let (forms, signed) = (b.place::<u32>("Forms"), b.place::<u32>("Signed"));
        b.key(shelf, "size", |size: &u32| i64::from(*size));
        b.serializable(input);
        b.port(input);
        b.param("offset", 0_u32);
        let ink = b.quantitative_place::<f64>("Ink");
        b.seed_amount(ink, 1.0);
        b.port(ink);
        b.seed(shelf, [1]);
        b.seed(input, [2]);
        b.seed(forms, [4]);
        b.transition(
            "Move",
            (TakeArc::new(input).named("x"),),
            (out.named("y"),),
            |x: Lent<u32>| (*x,),
        )
        .inline();
        let sign = b
            .transition(
                "Sign",
                (TakeArc::new(forms).named("x"),),
                (signed.named("y"),),
                |x: Lent<u32>| (*x,),
            )
            .inline()
            .waits_for_launch()
            .id();
        b.control(Control::inject("add", "Add", input, |_, _| 3));
        b.control(Control::launch("sign", "Sign", sign));
        b.control(Control::button("idle", "Idle", |_, _| Ok(None)));
        Ok(b.build()?)
    }

    /// What `method` is asked with at the desk, each answered with a result
    /// whether or not the net runs: a `press` for each shape of answer.
    fn asked(method: &str) -> Vec<Value> {
        match method {
            "load" => vec![json!({"net": "desk"})],
            "get_place_tokens" => vec![json!({"place": "Shelf"})],
            "get_token" => vec![json!({"id": "0"})],
            "launch" | "cancel" => vec![json!({"transition": "Sign"})],
            "inject" => vec![
                json!({"place": "In", "token": 5}),
                json!({"place": "Ink", "amount": 0.5}),
            ],
            "remove_amount" | "set_amount" => vec![json!({"place": "Ink", "amount": 0.25})],
            "switch_on" | "switch_off" => vec![json!({"transition": "Move"})],
            "set_param" => vec![json!({"param": "offset", "value": 1})],
            "distinct" => vec![json!({"key": "size"})],
            "press" => ["add", "sign", "idle"]
                .map(|control| json!({"control": control}))
                .to_vec(),
            "advance" => vec![json!({"by": 1})],
            "set_clock_rate" => vec![json!({"rate": 0})],
            _ => vec![json!({})],
        }
    }

    /// The lines of `method` asked of `owner`, and of the ticks a run then
    /// asks for.
    fn lines(owner: &mut Owner, method: &str, params: Value) -> Vec<Value> {
        let mut said = Vec::new();
        let mut next = Some(crate::Input::Request(Request {
            id: "1".into(),
            method: method.into(),
            params,
        }));
        while let Some(input) = next.take() {
            for outgoing in owner.handle(input) {
                if let Outgoing::Line(line) = outgoing {
                    said.push(serde_json::from_str(&line).expect("a JSON line"));
                }
            }
            next = owner.wants_tick().then_some(crate::Input::Tick);
        }
        said
    }

    /// An owner of the desk, `Sign` reserved, running or not.
    fn at_the_desk(running: bool) -> Owner {
        let nets = vec![crate::NetEntry::new("desk", desk).hosting(crate::Hosting::Continuous)];
        let mut owner = Owner::new(nets, Default::default(), std::time::Duration::from_secs(30));
        let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z"});
        lines(&mut owner, "load", json!({"net": "desk", "clock": clock}));
        let (reserve, of) = match running {
            true => ("start", json!({})),
            false => ("fire", json!({"transition": "Sign"})),
        };
        let told = lines(&mut owner, reserve, of);
        assert!(
            told.iter().any(|line| line["method"] == "reserved"),
            "{told:#?}"
        );
        owner
    }

    /// Whatever is asked, the answer says whether the net runs once that is
    /// done, and how often that has changed (PROTOCOL.md §6); of a method
    /// that looks at no net, `describe` or `shutdown`, it says neither.
    #[test]
    fn every_result_but_those_of_describe_and_shutdown_says_whether_the_net_runs() {
        for running in [false, true] {
            for method in NAMES {
                for params in asked(method) {
                    let case = format!("{method} {params}, running {running}");
                    let mut owner = at_the_desk(running);
                    let told = lines(&mut owner, method, params);
                    let answers: Vec<&Value> =
                        told.iter().filter_map(|line| line.get("result")).collect();
                    let [answer] = answers[..] else {
                        panic!("{case}: {told:#?}");
                    };
                    let said = (answer.get("running"), answer.get("running_stamp"));
                    let (runs, stamp) = match (method, running) {
                        ("describe" | "shutdown", _) => {
                            assert_eq!(said, (None, None), "{case}");
                            continue;
                        }
                        ("load" | "reset" | "stop", true) => (false, 2),
                        ("start", false) | (_, true) => (true, 1),
                        _ => (false, 0),
                    };
                    assert_eq!(said, (Some(&json!(runs)), Some(&json!(stamp))), "{case}");
                }
            }
        }
    }

    /// `params` numbered `number` by the viewer `anna`.
    fn numbered(mut params: Value, number: u64) -> Value {
        params["viewer"] = "anna".into();
        params["request_number"] = number.into();
        params
    }

    /// The `error` of the last of `lines`, `null` for a result.
    fn error(lines: &[Value]) -> Value {
        lines.last().expect("an answer")["error"].clone()
    }

    /// Whichever driving request it is, it takes its number, and sent again
    /// under that number it is refused, the state as it left it (PROTOCOL.md
    /// §6.7).
    #[test]
    fn every_driving_request_takes_its_number_and_changes_nothing_once_overtaken() {
        let driving = NAMES
            .into_iter()
            .filter(|name| Method::parse(name).expect(name).is_driving());
        for method in driving {
            for mut params in asked(method) {
                if method == "load" {
                    // On a clock that stands still, as the desk's does, so
                    // that two readings of a state are alike.
                    params["clock"] =
                        json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z"});
                }
                let case = format!("{method} {params}");
                let mut owner = at_the_desk(true);
                let told = lines(&mut owner, method, numbered(params.clone(), 4));
                assert!(
                    told.iter().any(|line| line.get("result").is_some()),
                    "{case}: {told:#?}"
                );
                let before = lines(&mut owner, "get_state", json!({}));
                let state = &before[0]["result"];

                let told = lines(&mut owner, method, numbered(params, 4));
                assert_eq!(told.len(), 1, "{case}: {told:#?}");
                assert_eq!(told[0]["error"]["code"], "overtaken", "{case}");
                assert_eq!(
                    told[0]["error"]["data"],
                    json!({"last_applied": 4, "running": state["running"],
                           "running_stamp": state["running_stamp"]}),
                    "{case}"
                );
                assert_eq!(lines(&mut owner, "get_state", json!({})), before, "{case}");
            }
        }
    }

    /// Any other method ignores both params, of the wrong kind too, and
    /// takes no number.
    #[test]
    fn a_request_that_drives_nothing_ignores_both() {
        let others = NAMES
            .into_iter()
            .filter(|name| *name != "shutdown" && !Method::parse(name).expect(name).is_driving());
        for method in others {
            let mut owner = at_the_desk(false);
            lines(&mut owner, "stop", numbered(json!({}), 3));
            for both in [
                json!({"viewer": "anna", "request_number": 1}),
                json!({"viewer": "anna", "request_number": 9}),
                json!({"viewer": 7}),
                json!({"request_number": "x"}),
            ] {
                let mut params = asked(method).remove(0);
                for (key, value) in both.as_object().expect("an object") {
                    params[key] = value.clone();
                }
                let told = lines(&mut owner, method, params);
                assert_eq!(error(&told), Value::Null, "{method} {both}");
            }
            let told = lines(&mut owner, "stop", numbered(json!({}), 3));
            assert_eq!(error(&told)["data"]["last_applied"], 3, "{method}");
        }
    }
}
