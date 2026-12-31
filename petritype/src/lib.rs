//! Typed, executable, observable Petri nets.
//!
//! A **place** is a bag of tokens of one Rust type, kept in order of arrival:
//! where several would do, the engine takes the oldest. A **token** is one
//! owned value with a stable [`TokenId`]. A **transition** consumes tokens,
//! runs an ordinary Rust closure, and lands the results. Every change to
//! the net is an [`Event`], so a visualiser can mirror the net in O(changes)
//! rather than O(state): an observer ([`Net::observe`]) is called at each,
//! and a net asked to keep its record ([`Net::record_events`]) keeps them
//! until read. A net that nothing observes builds no event at all.
//!
//! A program declares a net (places, tokens, transitions and the arcs
//! between them), reads it back, and fires it, one transition at a time or
//! several at once. An expected outcome is *data*, routed to an error place
//! like any other token, while a transition function that returns `Err` or
//! panics has **failed**: the panic is caught, the function goes back to
//! its slot, nothing is landed, and the tokens the firing took are back
//! where they were, with their ids, since a transition function is only
//! lent what it takes ([`Lent`]). The wiring below is checked when it
//! compiles. A transition function may return its outputs as a tuple with
//! one element per output arc, as a struct by name, or as one value [routed
//! by type](routing) along the output arcs its payloads fit; or it returns
//! any value, and a [placement
//! function](PlacementFunction::placement_function) written beside the net
//! answers a [`Placement`] of `(arc, token)` pairs, leaving the domain
//! function unchanged. What the compiler cannot check is checked when the
//! net is built, including two opt-in assertions,
//! [`NetBuilder::assert_acyclic`] and
//! [`NetBuilder::assert_no_source_transitions`], which together prove that
//! a net left to itself stops.
//!
//! ```
//! use petritype::{Does, Event, FiringId, InputToken, Launch, Lent, NetBuilder, PlacedToken, ReadArc, TakeArc};
//!
//! #[derive(Debug, Clone, PartialEq)]
//! struct Parcel {
//!     id: u32,
//!     weight: f32,
//! }
//!
//! #[derive(Debug, Clone)]
//! struct Config {
//!     max_weight: f32,
//! }
//!
//! let mut b = NetBuilder::new();
//! let inbox = b.place::<Parcel>("Inbox");                 // PlaceRef<Parcel>
//! let heavy = b.place::<Parcel>("Heavy");
//! let config = b.place::<Config>("Config");
//! b.port(inbox);                                          // where parcels come in
//! b.seed(inbox, [Parcel { id: 1, weight: 3.0 }]);
//! b.seed(config, [Config { max_weight: 10.0 }]);
//!
//! // A transition is a closure plus the wiring around it: one parameter per
//! // input arc, one returned element per output arc, each arc named. `TakeArc`
//! // takes the parcel, `ReadArc` lends the config to look at, and the heavy
//! // arc passes the parcel on, or nothing for a light one, as the `Option`
//! // returned for it says.
//! let weigh = b
//!     .transition(
//!         "Weigh",
//!         (TakeArc::new(inbox).named("parcel"), ReadArc::new(config).named("config")),
//!         (heavy.named("heavy").passing_on("parcel").at_least(0),),
//!         |parcel: Lent<Parcel>, config: &Config| {
//!             (if parcel.weight > config.max_weight { Some(parcel.pass_on()) } else { None },)
//!         },
//!     )
//!     .id();
//!
//! let mut net = b.build()?;
//! net.record_events(true);                                // keep what changes, to read
//!
//! // The declared net is where a view starts: no events, counters at zero.
//! // It reads the topology with `places()` and `transitions()`, and the
//! // marking with `tokens()`.
//! let (id, info) = net.transitions().next().unwrap();
//! assert_eq!((id, info.name), (weigh, "Weigh"));
//! assert_eq!(info.input_names, ["parcel", "config"]);
//! assert_eq!(info.inputs[1].1.does, Does::Read);
//! assert_eq!(net.count(inbox.id()), 1);
//! assert_eq!(net.state_counter(), 0);
//! assert_eq!(net.drain_events().count(), 0);
//!
//! // Input from outside the net: `&mut Net` is the single-writer guarantee.
//! let token = net.put(inbox, Parcel { id: 2, weight: 30.0 });
//! assert_eq!(net.count(inbox.id()), 2);
//! assert_eq!(net.token::<Parcel>(inbox.id(), token).unwrap().weight, 30.0);
//! assert_eq!(net.label(inbox.id(), token).unwrap(), "Parcel { id: 2, weight: 30.0 }");
//!
//! // Changes after that are events, which is what the view has to redraw.
//! assert_eq!(net.state_counter(), 1);
//! assert_eq!(
//!     net.drain_events().collect::<Vec<_>>(),
//!     [Event::Added { place: inbox.id(), token, firing: None }],
//! );
//!
//! // Firing is the net running. `fire(None)` asks the selector for one of the
//! // transitions that could fire and launches it, and `wait` lands it. The
//! // first parcel is light, so the `Option` output produces nothing.
//! assert_eq!(net.enabled(), [weigh]);
//! let firing = net.fire(None)?.expect("Weigh is enabled");
//! assert_eq!(firing.transition(), weigh);
//! net.wait(&[firing])?;
//! assert_eq!(net.count(heavy.id()), 0);
//!
//! // `Launch::WAIT` launches and waits in one call. The second parcel is heavy.
//! net.fire_with(None, Launch::WAIT)?;
//! assert_eq!(net.count(heavy.id()), 1);
//!
//! // Inbox is empty now, so nothing is enabled: the net is at rest.
//! assert!(net.enabled().is_empty());
//! assert_eq!(net.fire(None)?, None);
//! assert_eq!(net.counts().landed, 2);
//!
//! // Two events per firing, sharing its id: `Launched` names every token it
//! // took or read, each with its arc, and when it launched, and `Landed`
//! // every token it produced. The second firing took the parcel put in above.
//! let events: Vec<Event> = net.drain_events().collect();
//! let landed = net.tokens(heavy.id()).next().unwrap().0;
//! let rules = net.tokens(config.id()).next().unwrap().0;
//! let second = FiringId::new(2);
//! assert_eq!(events.len(), 4);
//! let Event::Launched { launched_at, .. } = events[2] else { unreachable!() };
//! assert_eq!(
//!     events[2..],
//!     [
//!         Event::Launched {
//!             firing: second,
//!             transition: weigh,
//!             launched_at,
//!             due_at: None,
//!             deadline_at: None,
//!             tokens: Some(vec![
//!                 InputToken { arc: 0, place: inbox.id(), id: token, does: Does::Take },
//!                 InputToken { arc: 1, place: config.id(), id: rules, does: Does::Read },
//!             ]),
//!             launch_value: petritype::control::Value::None,
//!             room_reserved: Vec::new(),
//!             left_behind: Vec::new(),
//!             times: None,
//!             amounts: Vec::new(),
//!         },
//!         Event::Landed {
//!             firing: second,
//!             transition: weigh,
//!             produced: vec![PlacedToken { arc: 0, place: heavy.id(), id: landed }],
//!             note: None,
//!             amounts: Vec::new(),
//!         },
//!     ],
//! );
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Firing: launched, in flight, landed
//!
//! The [`fire`](Net::fire) above launches a firing and returns at once: its
//! tokens are out of their places and its transition function runs on a
//! thread of its own. The transition function's result waits with the net
//! until a call lands it: [`wait`](Net::wait), which blocks until the
//! firings it is given have ended, [`catch_up`](Net::catch_up), which lands
//! what has returned and never blocks, for a program that draws frames, or
//! the next `fire`, [`step`](Net::step) or [run](drivers).
//!
//! ```
//! use petritype::{Lent, NetBuilder, TakeArc};
//!
//! let mut b = NetBuilder::new();
//! let inbox = b.place::<u32>("Inbox");
//! let out = b.place::<u32>("Out");
//! b.seed(inbox, [21]);
//! let double = b
//!     .transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,))
//!     .id();
//! let mut net = b.build()?;
//!
//! // Launch: the token leaves Inbox now, and the transition function starts.
//! let firing = net.fire(double)?.expect("named: launched, or refused");
//! assert_eq!(net.count(inbox.id()), 0);
//! assert_eq!(net.in_flight(), [double]);
//!
//! // Landing: the net writes, as it is the only thing that ever does.
//! let outcomes = net.wait(&[firing])?;
//! assert!(outcomes[0].landed());
//! assert!(net.in_flight().is_empty());
//! let token = net.tokens(out.id()).next().expect("one token landed").0;
//! assert_eq!(net.token::<u32>(out.id(), token), Some(&42));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A transition function may be slow, so a program starts it and lands it a
//! frame later, while the net remains the single writer: it changes only
//! inside a call the program makes on it. Taking the tokens at launch is
//! also what resolves conflicts: a peer transition that wanted one of them
//! is simply not enabled any more, with no locks anywhere. A token a read
//! arc such as [`ReadArc`] chose stays in its place, and the firing holds a
//! share of it until it lands: any number of firings may read one token at
//! once, and an arc that takes passes over it for the oldest free token. So
//! every transition function runs while its firing is in flight, and a
//! driver treats every transition alike.
//!
//! # Where things are
//!
//! - [`NetBuilder`] declares places and transitions and produces a [`Net`].
//! - [`PlaceRef<T>`] is the typed handle a builder hands back, stamped with
//!   the [`NetId`] of its net; [`PlaceId`], [`TransitionId`] and [`TokenId`]
//!   are the erased ids that events and the read API speak in.
//! - The input arcs say how a transition reads a place, and so what its
//!   transition function is handed. Each is made from its place with `new`,
//!   given the rest by chainable methods, and named last with `named`
//!   ([`NamedArc`]), unless the field of a struct of inputs names it:
//!   [`TakeArc`] takes a token, the oldest a [`Filter`] accepts if it has
//!   one, or with [`list_of`](TakeArc::list_of) a list of them
//!   ([`ListOf`]); [`ResetArc`] takes every token, waiting for one only
//!   with [`at_least(1)`](ResetArc::at_least); [`ReadArc`] and
//!   [`SurveyArc`] lend one token or every token to look at where they lie,
//!   so they ask no `Clone` and read a place of net-carrying tokens.
//!   [`ArcKind`] is what an arc declares with its type forgotten: what it
//!   [does](Does) and how many ([`Count`]). An output arc is a place with
//!   its name, [`PlaceRef::named`], an [`OutputArc`]: one new token each
//!   firing unless it declares how many ([`OutputCount`]) or that it
//!   [passes on](OutputArc::passing_on) what an input arc took. An arc that
//!   takes from a place of net-carrying tokens names every place of their
//!   nets its transition function changes, each with what it puts and
//!   removes there ([`Reach`], [`Removal`]), `.reaching([Reach::new("Orders
//!   In").passing_on("order")])`: a drawing shows them, the function
//!   changes those places alone, and a most at a place with a
//!   capacity, less the least removed, is reserved in the net taken.
//! - [`#[derive(Inputs)]`](Inputs) wires a transition function's inputs
//!   **by name** rather than by position: on a struct with one field per
//!   input, it generates a struct of arcs with the same field names, each
//!   field wired to any input that [`Reads`] its type. The transition
//!   function takes the struct, which names no place and no kind of arc, so
//!   one library function serves nets that read its inputs differently; the
//!   struct of arcs is one position of the input tuple, its arcs in field
//!   order. [`#[derive(Outputs)]`](Outputs) does the same for what a
//!   transition function returns: a struct of outputs, each field wired to
//!   a place that [`Accepts`] its type, which is the whole of the
//!   transition's outputs. With [`#[derive(Routed)]`](Routed) these are the
//!   three ways to wire a transition function: by position (tuples), by
//!   name (these), by type (routing).
//! - [`IntoTokens`] decides how many tokens one returned output is worth, and
//!   [`IntoOutcome`] tells outputs from failure.
//! - [`RoutedOutput`] is the second output form: a transition function that
//!   returns a value rather than a tuple has each payload sent along the
//!   output arc its type fits, which is what [`#[derive(Routed)]`](Routed)
//!   and [`Either`] are for. See the [`routing`] module.
//! - [`Placement`] is what a placement function answers: an ordered list of
//!   `(arc, token)` pairs, each output arc named by its handle
//!   ([`OutputArcRef`]), for choosing between output arcs into places of the
//!   same type, for fanning out, or for the order tokens of several arcs
//!   arrive in one place. [`PlacementFunction::placement_function`]
//!   composes the function *after* a transition function, under a name, so
//!   the domain function keeps knowing nothing about the net, and a pair
//!   along an arc that is not one of the transition's is a
//!   [`PlacementError`] that fails the firing without writing anything.
//! - [`Net::places`], [`Net::transitions`], [`Net::tokens`], [`Net::label`]
//!   and [`Net::token`] read the net. [`Net::observe`] follows it: an
//!   observer is called at every change, with the event, the way down to the
//!   net it happened in, and that net as the event left it. Its failure
//!   disturbs no change: the net carries on and counts it
//!   ([`Net::observer_failures`]), unless it was attached to stop
//!   ([`Observing`]). [`Net::record_events`] asks the net to keep its record, which
//!   [`Net::drain_events`] reads. Neither is on unless asked, and a net that
//!   nothing observes builds no event.
//! - [`Net::arcs`] is that same wiring one arc at a time, as [`ArcInfo`]:
//!   place → transition with the [`ArcKind`] saying how it is read, or
//!   transition → place with the name the transition function's result is
//!   given by and what the arc declares. It is what a diagram draws.
//! - [`Net::extend`], [`Net::put`], [`Net::set_tokens`], [`Net::remove`],
//!   [`Net::take`] and [`Net::replace`] change the marking from outside, and
//!   [`Net::try_extend`], [`Net::try_put`], [`Net::try_set_tokens`] and
//!   [`Net::try_take`] are the first three and the take for a caller that
//!   handles a refusal. A take hands back the oldest tokens of a place, and
//!   a net one carries leaves the tree, going by a copy of its clock.
//! - Every net is **encapsulated** unless its definition declares it exposed: from
//!   outside it (a transition function of the net around it, the program
//!   and its drivers, a runner's `inject`), tokens are written only at its
//!   [ports](NetBuilder::port), and a write anywhere else is
//!   [`NetError::EncapsulatedNet`], which says the three ways to make it
//!   land: mark the place as a port, start the net with the token in its
//!   definition, or declare the net exposed with [`NetBuilder::exposed`].
//!   [`Net::is_encapsulated`] and [`Net::is_exposed`] read it. Its own
//!   transitions, controls and seeds are inside. A transition function
//!   changes a net it holds only at the places its arc names, an
//!   encapsulated one at its ports, and no encapsulated net inside it; an
//!   encapsulated net shields the nets inside it from the program and the
//!   runner ([`EncapsulatedRefusal`] says which refusal it was). A
//!   transition function is lent a net it takes as a [`CarriedNet`], which
//!   reads it and writes at its ports and has no knobs: the knobs and
//!   firing by name are the program's.
//! - [`Command`] is that same input with the types forgotten, for a sender
//!   that holds no `&mut Net`, across a channel from a UI thread, or from a
//!   source that never knew the types, and what a control gives: a write,
//!   a switch, a parameter, a fire, a launch or a cancel. [`Net::apply`]
//!   carries one out, checking at run time the types that the typed calls
//!   have checked when they compile, and hands back the firing a fire, a
//!   launch or a cancel made; it is all-or-nothing, so a [`CommandError`]
//!   means the net neither changed nor said anything. With the `serde` feature,
//!   `JsonCommand` is the same instruction addressed by name and carrying
//!   `serde_json` values, which `Command::from_json`, `Command::to_json`
//!   and `Net::apply_json` translate.
//! - A net parameter is a named value the net carries that is not a token
//!   (a tuning constant, an address, this run's configuration), given with
//!   [`NetBuilder::param`]. [`Param<T>`](Param) is the input that asks for
//!   one by name, `Param::<T>::named("rate")`, beside the arcs, and hands
//!   the transition function a clone; a name the net lacks is a
//!   [`BuildError::MissingParam`]. [`Net::set_param`] replaces it between
//!   steps (an [`Event::ParamChanged`], and never a surprise for a firing
//!   already in flight), [`Net::param`] reads it, a [`Guard`] that names it
//!   is handed it, and a standard filter compares a key with it
//!   ([`Parameter`]). Parameters are not nodes: they are in no [`ArcInfo`],
//!   and appear in a diagram only as the names on
//!   [`TransitionInfo::param_names`].
//! - A quantitative place, declared with
//!   [`NetBuilder::quantitative_place`], holds one number in place of
//!   tokens, an `i64` or an `f64`: its [`QuantityRef`] is no [`PlaceRef`],
//!   so no arc or call of tokens takes it. A transition takes a fixed amount
//!   from one, reads one there, surveys what is there, is inhibited by an
//!   amount or puts one, each along an arc of its own
//!   ([`TransitionBuilder::amount_arc`]), and a function that names an arc that
//!   takes, reads or surveys is handed an [`AmountArc`]. [`Net::level`] reads it, and
//!   [`Net::add_amount`], [`Net::remove_amount`] and [`Net::set_amount`]
//!   change it, told as [`Event::AmountAdded`] and [`Event::AmountRemoved`].
//!   One of `f64` has two tolerances, an
//!   [absolute](NetBuilder::absolute_tolerance) and a
//!   [relative](NetBuilder::relative_tolerance) one, which say how far apart two
//!   amounts there may be and still be the same amount. A net that holds one is saved, loaded and served by the runner as any other is.
//! - [`Net::snapshot`] is the net's state, owned and independent: the
//!   marking, the switches, the in-flight set, the parameters and the
//!   counters, for a renderer on another thread or a test comparing two
//!   moments. It is a [`Snapshot`] and not a `Net` because transition
//!   functions cannot be cloned (a what-if copy is a second `build()`), and
//!   it is a `Result` because a
//!   [`place_no_clone`](NetBuilder::place_no_clone) place cannot copy its
//!   tokens ([`NetError::NoClonePlace`]).
//! - [`NetBuilder::key`] declares a *key* of a place's tokens: a named
//!   attribute that a function the author writes derives from every token,
//!   so the token type needs nothing for it. The function's return type, a
//!   [`KeyType`], gives the key its [`KeyKind`] (a string, a whole number,
//!   true or false, or a number with a fraction, compared by order only); a
//!   number with a fraction that is not finite is refused where the token
//!   would land ([`KeyRefused`]); a function that returns an `Option`
//!   declares a key that may be absent. [`Net::keys`] reads one token's
//!   [`Keys`]; [`Net::query`] finds every token a [`Query`] keeps, its
//!   [`Filter`] and the places it is limited to, as [`Match`]es in place
//!   order then token order, from an index the net keeps up to date as
//!   tokens come, go and change; and [`Net::distinct_values`] lists the
//!   values a key takes, in order of first appearance, which is what a
//!   viewer makes its tabs of. A [`Snapshot`] answers the same questions by
//!   scanning. The same index lets an arc with a filter find its token, and
//!   [`Net::first_match`] asks which token that is. The [`filter`] module
//!   is the filters: the standard ones, a designer's
//!   ([`Filter::function`]), and the filter over all the tokens of a reset
//!   or survey arc ([`ResetArc::filter_all`]). A transition chooses by
//!   another input of the same firing, "the unit this order names", with
//!   the guard [`Guard::same_key`], which pairs through the index. Where a
//!   net a token carries changes and a key cannot be worked out again, the
//!   change stands, the token rests without keys, and a run ends with the
//!   [`KeyRefused`], any other call panicking with it.
//! - [`Net::topology`] (and [`Snapshot::topology`]) is the net's *shape*,
//!   owned: places, transitions and arcs with no tokens and no switches, as
//!   a [`Topology`] that a render thread or a runner can hold without a
//!   borrow. [`Snapshot::arcs`] is [`Net::arcs`] on a snapshot.
//! - **enabled** and **switched on** are two different questions:
//!   [`Net::switch_on`] / [`Net::switch_off`] work the author's on/off switch,
//!   while a transition is *enabled* when it is switched on, a binding
//!   exists, its firing fits its places' limits
//!   ([`NetBuilder::capacity`], [`NetBuilder::minimum`]), and fewer of its
//!   firings are reserved, in flight or between tries than its
//!   auto-concurrency. A binding
//!   is a choice of tokens for every input arc that the arcs' filters and
//!   the guard accept, found by one search, arcs in declaration order and
//!   tokens oldest first.
//! - [`Net::enabled`] says what could fire now, and
//!   [`Net::transition_statuses`] and [`Net::transition_status`] where each
//!   transition stands with respect to firing ([`TransitionStatus`]): the
//!   place's limit that alone holds it back, what outranks it, when it is
//!   due, and which of its functions failed. [`Net::waiting`] says what a
//!   whole net waits for, one of the kinds of [`Waiting`], each with the
//!   names and instants it speaks of.
//!   [`Net::fire`] launches a named transition or the net's choice, and
//!   [`Net::step`] a maximal step of the net's own transitions; each
//!   returns at launch with its [`Firing`]s, which [`Net::wait`] and
//!   [`Net::catch_up`] land, and [`Net::fire_with`] and [`Net::step_with`]
//!   wait in the same call ([`Launch`]). A firing whose transition function
//!   returns `Err` or panics fails: its [`Outcome`] holds a
//!   [`FiringFailed`]. A choice that cannot be made is a
//!   [`SelectionFailed`]: a priority that is not a finite number, or a
//!   selector that declined or named a transition it was not offered. A
//!   named fire of a transition held back by a higher one is refused,
//!   [`Outranked`].
//! - A take arc lends its transition function the token, [`Lent`], which
//!   the function may pass on to an output ([`PassOn`], beside
//!   new tokens in [`Out`]); a failed firing has every token it took back
//!   where it was. [`Panicked`] is what a caught panic looks like once it
//!   is a failure like any other.
//! - [`Net::in_flight`] and [`Net::is_in_flight`] name the transitions with
//!   a firing in flight, and [`Net::firings_in_flight`] the firings. Up to a
//!   transition's [auto-concurrency](TransitionBuilder::auto_concurrency) of
//!   its firings may be reserved, in flight or between tries at once, and
//!   its status's
//!   [`enabling_degree`](TransitionStatus::enabling_degree) says how many
//!   more could start now. [`Net::net_held_by`] and [`Net::token_held_by`]
//!   name the firings that hold a net inside or a token, and
//!   [`Net::in_flight_summary`] counts what is under way at any depth.
//! - [`Net::cancel_in_flight`] first lands what has returned, then cancels
//!   what is still under way in the net and the nets inside it, and hands
//!   back both; [`Net::cancel`] cancels one firing, reserved or between
//!   tries.
//! - [`Nested`] is a token type that carries Petri nets of its own, and
//!   [`NetBuilder::place_nested`] the place that holds such tokens.
//!   [`Net::nested`] reads a token's inner nets. An unnamed [`Net::fire`]
//!   fires one transition, in the net or in one of its inner nets, its
//!   [`Firing::path`] saying where: the net and its inner nets have
//!   [turns](Nested#turns), but for the inner nets of a place that leaves them
//!   to the program ([`NetBuilder::autonomous`]); it is in flight like any other, and
//!   [`Net::wait`] waits for it. [`Net::is_quiescent_deep`] asks
//!   whether the net is quiescent, with no transition enabled and no firing
//!   under way at any depth, and a token's key `quiescent` says it of the nets
//!   the token carries, for the filter of an arc and a query
//!   ([`filter`]). [`Net::completed`] asks whether the net has reached the goal
//!   that it declares ([`NetBuilder::completion_criterion`]), and a token's key
//!   `completed` says it of those nets. [`Net::nested_scope`] is the
//!   reach inside for a caller that is not a transition function; a net
//!   inside is held still while a firable transition of the net around
//!   waits for the token that carries it ([`NetHeld`]). What an inner net
//!   records comes out in the outer net's record as an [`Event::Nested`],
//!   with the place and token it happened in and the inner net's own
//!   [`NetId`], which does not change as the token moves;
//!   [`Net::net_in_tree`] finds the net by that id and
//!   [`Net::net_in_tree_scope`] reaches into it, at any depth.
//!   [`Net::place_ref`] finds an inner place's typed handle by name. With
//!   the `serde` feature such tokens can be saved, restored and copied
//!   (below).
//! - The [`style`] module is how a net's tokens and places look, as data a
//!   viewer draws: [`NetBuilder::styled`] gives a place's tokens their
//!   [`TokenStyle`](style::TokenStyle), [`Net::style`] reads one token's
//!   fill, and [`NetBuilder::place_style`] fills a place with it.
//! - A *group* is a named set of a net's places and transitions that only
//!   drawings read, for a large flat net that is read by its parts:
//!   [`NetBuilder::group`] declares one, [`NetBuilder::in_group`] and
//!   [`TransitionBuilder::group`] put a node in it, and [`Net::groups`],
//!   [`PlaceInfo::group`] and [`TransitionInfo::group`] read them back.
//!   Firing, turns, ids, saving and the events are those of the same net
//!   with no groups.
//! - The [`control`] module is the buttons a net declares:
//!   [`NetBuilder::control`] adds a [`Control`](control::Control),
//!   [`Net::controls`] lists them for a viewer's legend, and [`Net::press`]
//!   hands one's function its widget's value and applies the one
//!   [`Command`] it gives, whole or not at all, every effect an ordinary
//!   [`Event`]; a press of a fire control is a fire.
//! - Every transition function runs on another thread unless its transition
//!   is [`inline`](TransitionBuilder::inline) or async, within a thread
//!   limit that every launch is judged against, 16 unless the call states
//!   another ([`Launch`]): a function that would exceed it waits for a
//!   thread ([`WaitingForThread`]). Every firing keeps to
//!   its transition's
//!   [`real_time_limit`](TransitionBuilder::real_time_limit), five minutes
//!   unless the net or the transition says otherwise. A firing past it
//!   fails; a transition function on a thread that has not returned is
//!   abandoned, and nothing in its tree launches until it returns
//!   ([`Net::abandoned`]): a run that would launch there ends with
//!   [`FunctionStillRunning`], or waits for the return where the transition
//!   is switched off when a firing of it fails. A transition function may
//!   ask for its firing with [`AskFiring`].
//! - A transition's [`tries`](TransitionBuilder::tries) are how many times a
//!   firing's function may be started, a
//!   [wait](TransitionBuilder::wait_between_tries) between them, and
//!   [`switched_off_when_failed`](TransitionBuilder::switched_off_when_failed)
//!   switches it off when a firing of it fails, until [`Net::switch_on`]:
//!   that failure ends no run.
//! - A function may be async ([`NetBuilder::transition_async`]): handed
//!   owned loans ([`Loan`], [`ReadLoan`]), it returns a `Send` future that
//!   a task of the program's executor runs, through the [`Spawner`] given
//!   to the outermost net ([`Net::set_spawner`]). It takes no thread, and
//!   a firing that ends before it does stops it by dropping its future, once
//!   no step of it is running. A wait that would block an executor of the
//!   calling thread is refused ([`WaitWouldBlock`]).
//! - Every tree of nets goes by one [`Clock`], real or simulated, which
//!   [`NetBuilder::clock`] chooses and [`Net::advance`] moves: every
//!   instant a net tells is on it, and every real time the engine counts
//!   is read from its source, a [`RealTime`], which a test makes a
//!   [`ManualTime`] it moves by hand. [`Net::set_clock`] gives a net built
//!   already another clock, a [`HorizonForRunsInside`] says how far a run
//!   asked of a net inside may move it, [`Net::next_due`] tells the next instant anything
//!   is due, and [`Net::recheck_in`] how long until a run would look again.
//! - [`drivers::run`] drives a net until it has nothing left to fire, and
//!   [`drivers::run_indefinitely`] drives it until its
//!   [`RunSignal`](drivers::RunSignal) says stop, by rounds in both: each
//!   lands what has come home, launches, lands again, and is followed by
//!   the next at once if anything changed; else the run waits for a
//!   transition function, the signal or a time-out, never for a fixed time.
//!   [`Mode`](drivers::Mode) picks the loop: sequential, where the selector
//!   chooses one transition at a time, or concurrent, where everything
//!   enabled is launched at once, each launch the selector's choice, in the
//!   net and in the nets inside it in turn,
//!   each only when its transition function can start within the run's
//!   thread limit, a transition function using `1 / per_thread` of a thread
//!   ([`TransitionBuilder::per_thread`]); [`Limits`](drivers::Limits) ends
//!   a run by its launches or at an instant, launching nothing after it, or
//!   blows a fuse on one that will not stop, as it is about to launch one
//!   firing more; a failed firing ends the run; and
//!   [`RunSummary`](drivers::RunSummary) reports what the call did.
//! - [`TransitionBuilder::guard`], given a [`Guard`] handed the input
//!   arcs and parameters it names ([`Guard::function`], [`Guard::same_key`],
//!   [`Guard::all_of`]), decides what is enabled. A [`Priority`]
//!   ([`TransitionBuilder::priority`], a number or a function of the same
//!   inputs) holds lower transitions back: a transition is
//!   [firable](crate::TransitionStatus::firable) while no transition of higher priority is
//!   firable or in flight. Of the firable transitions that can launch, the
//!   net's [`Selector`] ([`NetBuilder::selector`]) picks one, or its
//!   [`TieBreak`] (first declared, last declared for flow order, or round
//!   robin for turns).
//! - [`TransitionBuilder::binding_function`], given a [`BindingFunction`],
//!   says what a firing takes, before it starts and within what its arcs
//!   declare: it is handed the [`Candidates`] of each arc it decides, with
//!   the [`Level`] of the arc's place, and its answer is judged against
//!   every limit and never cut. See the [`binding_function`] module.
//! - A net keeps what it works out of each transition, its binding, priority
//!   and enabling degree, and works it out again only once a change that can
//!   reach it has come: a token arriving, leaving, read or freed on one of
//!   its places or changing in a net it carries, a parameter it names, its
//!   switch, its own firings. So a guard, a filter, a priority and a
//!   binding function depend only on what the net hands them, and a
//!   key function only on its token, unless the transition declares
//!   [`TransitionBuilder::reads_external_state`]: then it is asked again in
//!   each piece of work, a choice, a step, a round of a run or a reading,
//!   and once only within one. A lock inside a token, changed without the
//!   net knowing, is external state; where outside state can be a parameter
//!   or a token, that is better, being drawn and followed exactly.
//!   [`Net::check_kept_answers`] has a net check what it keeps, for tests.
//! - [`NetBuilder::assert_acyclic`] and
//!   [`NetBuilder::assert_no_source_transitions`] are the two opt-in checks
//!   [`NetBuilder::build`] makes: no loop in the token flow, and every
//!   transition consuming at least one token. The pair is a static proof
//!   that the net comes to rest ([`BuildError::Cycle`],
//!   [`BuildError::SourceTransition`]); each alone proves less, and their
//!   docs say how much.
//!
//! # Features
//!
//! - `serde`: adds `NetBuilder::serializable`, `Net::json` and
//!   `Snapshot::json`, for inspectors
//!   that want structure rather than a `Debug` string, and `JsonCommand`
//!   with `Command::from_json`, `Command::to_json` and `Net::apply_json`, for
//!   input that arrives as JSON rather than as Rust values.
//!   With it a parameter ([`NetBuilder::param`]) is data that a save keeps,
//!   checked as it is given and at every set, which a `set_param` command may
//!   set by its name. [`PlaceId`],
//!   [`TransitionId`] and [`TokenId`] become `Serialize`/`Deserialize` as
//!   bare numbers; [`NetId`] becomes `Serialize` only, as the opaque,
//!   process-local id an [`Event::Nested`] names its inner net by, never
//!   something to read back. [`Event`], [`ArcInfo`], [`ArcKind`] and [`Topology`]
//!   become `Serialize` (never `Deserialize`) in that id form, for logs and
//!   tests; [`PlaceInfo::serializable`] says which places were marked.
//!   `Net::export_marking` writes every place's tokens as a `Marking` (JSON
//!   by place name, oldest first) and `Net::import_marking` replaces the
//!   whole marking with one, emitting a single [`Event::Resynced`]. A
//!   `Templates` registry builds nets by name and stamps them, so that a
//!   `Net` is itself `Serialize` (`{"template", "marking", "params",
//!   "built_with"?, "switched_on", "autonomous", "counts", "highest_firing"}`) and `Deserialize`, rebuilt from the registry
//!   in `Templates::scope`, and `Net::duplicate` copies one: which is how a token
//!   that carries a net is saved, loaded, and snapshotted
//!   ([`Nested`] gains `duplicate`). [`KeyValue`] becomes `Serialize` and
//!   `Deserialize` as the bare JSON string, integer, boolean or number it
//!   is, [`KeyKind`] and [`KeyInfo`] `Serialize`, [`Keys`] `Serialize` as an
//!   object, and [`Filter`] `Serialize` in the protocol's shape (places by
//!   id); an arc's filter is then on its [`ArcInfo`]. (All of these are
//!   hidden from this page unless the feature is on.)
//! - `tokio`: adds `petritype::tokio`, a [`Spawner`] for a Tokio runtime,
//!   its kind read from the runtime's flavour, in one line:
//!   `net.set_spawner(petritype::tokio::current()?)?`, or
//!   `petritype::tokio::from_handle(handle)` outside the runtime.

#![warn(missing_docs, missing_debug_implementations, unreachable_pub)]
#![forbid(unsafe_code)]

/// The README's samples, run as doc tests so that they stay true.
#[cfg(doctest)]
#[doc = include_str!("../../README.md")]
struct Readme;

mod amount_arcs;
mod amount_given;
mod amount_writes;
mod arc;
mod arc_limits;
mod arity;
mod aside;
pub mod binding_function;
mod builder;
mod carried;
mod clock;
mod command;
mod completion;
pub mod control;
mod deep;
pub mod drivers;
#[cfg(feature = "serde")]
mod duplicate;
mod encapsulated;
#[cfg(feature = "serde")]
mod enum_form;
mod erased;
mod error;
mod event;
mod exact_fraction;
#[cfg(feature = "serde")]
mod exact_reals;
pub mod filter;
mod filter_answers;
mod firing;
mod firing_info;
pub mod guard;
mod ids;
mod in_tree;
mod index;
#[cfg(feature = "serde")]
mod json_form;
mod kept;
mod keys;
mod lent;
mod limits;
#[cfg(feature = "serde")]
mod load;
mod loan;
#[cfg(feature = "serde")]
mod marking;
mod nested;
mod net;
mod net_keys;
mod observe;
mod one_call;
mod outside;
mod param;
mod place;
mod placement;
pub mod priority;
mod quantity;
mod quantity_place;
mod reach;
#[cfg(feature = "serde")]
mod read_back;
pub mod routing;
mod runs_inside;
mod said;
mod sealed;
mod search;
mod shared_answers;
mod shares;
mod sharing;
mod snapshot;
#[cfg(feature = "serde")]
mod strict;
pub mod style;
mod summary;
#[cfg(feature = "serde")]
mod template;
mod thread_limit;
pub mod timing;
#[cfg(feature = "tokio")]
pub mod tokio;
mod topology;
mod transition;
mod transition_fn;
mod waiting;
mod waits;
mod whole_subnet;
mod why_ended;
#[doc(hidden)]
pub mod wiring;

pub use amount_arcs::{Amount, AmountArc};
#[doc(hidden)]
pub use amount_arcs::{
    AmountArcDoes, AmountArcInfo, AmountByName, AmountDoes, AmountSurveyArc, FiringAmount,
    FixedAmountArc, NamedAmountArc,
};
#[doc(hidden)]
pub use amount_given::{
    AmountFault, AmountsRefused, GivenAmount, MostDeclared, MostToDeclare, PutByFunctionArc,
};
#[doc(hidden)]
pub use amount_writes::AmountAct;
pub use arc::{
    ArcInfo, ArcKind, AtMost, Count, Does, InhibitorArc, InputArc, InputArcs, ListOf, NamedArc,
    OutputArc, OutputArcRef, OutputCount, ReadArc, Reads, ResetArc, SurveyArc, TakeArc,
};
pub use binding_function::{
    BindingBound, BindingFn, BindingFunction, BindingFunctionInfo, Candidates, Level, LevelBuilder,
};
pub use builder::NetBuilder;
pub use carried::CarriedNet;
/// The type of every instant a net tells, on its [`Clock`]: std's
/// `SystemTime`, or on `wasm32`, where std has no clock, `web-time`'s, which
/// reads the page's and has the same methods.
pub use clock::SystemTime;
pub use clock::{Clock, DueKind, HorizonForRunsInside, ManualTime, RealTime};
pub use command::Command;
#[cfg(feature = "serde")]
pub use command::JsonCommand;
pub use completion::{CompletionCriterion, CriterionBuilder, CriterionHandle};
#[doc(hidden)]
pub use error::{AmountReadBy, ReasonKind, told_together};
pub use error::{
    ArcLimit, BindingFunctionRefusal, BuildError, CarrierNames, CommandError, ControlError,
    CriterionRefusal, DeadlineFailed, DeadlinePassed, DueFirst, EncapsulatedRefusal, FilterRefusal,
    FiringFailed, FiringOutOfReach, FunctionRefusal, FunctionStillRunning, FunctionUse,
    GuardRefusal, KeyFault, KeyRefused, LaterFailure, LevelRefusal, LevelRefused, Named, NetError,
    NetHeld, NoSpawner, NotDue, NotEnabledReason, NotReserved, OutOfReach, OutputFault,
    OutputRefused, Outranked, Panicked, PassOnFault, PassOnRefused, PathStep, PressError,
    ReachRefused, ResultRefusal, SelectionFailed, SelectionFault, ThreadUnavailable, TimedOut,
    TokenUse, WaitFailed, WaitWouldBlock, WaitingForThread,
};
#[cfg(feature = "serde")]
pub use error::{NoJsonForm, TemplateError};
pub use event::{Event, FailureKind, InputToken, PlacedToken};
#[cfg(feature = "serde")]
#[doc(hidden)]
pub use exact_reals::json_from_text;
pub use filter::{Comparison, Filter, FilterFunction, FilterOverAll, Operand, Parameter, Query};
pub use firing::{
    Firing, FiringBetweenTries, FiringInFlight, FiringReserved, FiringTask, Holder, Launch,
    Outcome, Outranker, Reservation, SpawnRefused, Spawner, TakenToken, TieBreak, TransitionStatus,
    Waited,
};
#[doc(hidden)]
pub use firing::{FiringStage, FiringUnderWay};
pub use firing_info::{AskFiring, FiringInfo};
pub use guard::{ArcKey, Guard, GuardFn, GuardFunction, GuardInfo};
pub use ids::{
    FiringId, GroupRef, NetId, PlaceHandle, PlaceId, PlaceRef, QuantityRef, Readable, SubnetRef,
    TokenId, TransitionId,
};
pub use in_tree::NetInTree;
pub use keys::{KeyInfo, KeyKind, KeyType, KeyValue, Keys, Match};
pub use lent::{CarryOn, Lent, Out, PassOn, PassOnAll};
pub use limits::{Holding, LeftBehind, Limit, RoomReserved};
pub use loan::{Loan, ReadLoan};
#[cfg(feature = "serde")]
pub use marking::Marking;
pub use nested::Nested;
#[doc(hidden)]
pub use nested::SubnetObservers;
pub use net::{Net, PlaceInfo};
pub use net_keys::Unjudged;
pub use observe::{Inside, ObserverId, Observing};
#[doc(hidden)]
pub use one_call::FailedKey;
pub use param::Param;
pub use placement::{Placement, PlacementError, PlacementFunction, WithPlacementFunction};
pub use priority::{
    Offered, Priority, PriorityFn, PriorityFunction, PriorityInfo, Selector, SelectorFn,
};
#[doc(hidden)]
pub use quantity::text_of_a_real;
#[doc(hidden)]
pub use quantity_place::{
    AnyAmount, AnyLevel, GivenLimit, NotRead, QuantityKind, limits_contradictions,
};
pub use reach::{Reach, Removal};
pub use routing::{Either, RoutedOutput};
pub use said::NetMention;
#[doc(hidden)]
pub use said::for_a_reader;
pub use snapshot::Snapshot;
#[cfg(feature = "serde")]
#[doc(hidden)]
pub use strict::strictly_from_value;
pub use summary::{InFlightSummary, LongestFiring};
#[cfg(feature = "serde")]
pub use template::{Params, Templates};
pub use timing::{
    Every, Timing, TimingArgument, TimingFn, TimingFunction, TimingInfo, TimingRefusal, WaitFn,
};
pub use topology::{Topology, TopologyPlace, TopologyTransition};
pub use transition::{
    Abandoned, Batch, Counts, ExternalState, Runs, TransitionBuilder, TransitionInfo,
};
#[doc(hidden)]
pub use transition::{NoFunction, WithFunction};
pub use transition_fn::{
    Accepts, AsyncTransitionFn, IntoOutcome, IntoTokens, OutputPlaces, PositionalOutputs,
    TransitionFn, marker,
};
pub use waiting::WaitingAmount;
pub use waiting::{
    ClockWaiting, FailureInside, FreeTokenWaiting, HeldWaiting, HolderState, LaunchWaiting,
    SwitchWaiting, ThreadWaiting, Waiting, WaitingHolder, WaitingToken, WorkInside,
};
#[doc(hidden)]
pub use whole_subnet::{KeptBy, PortUse, SubnetInUse};
pub use why_ended::{EndReason, HeldBackBy, NotFiredHere, WaitedFor, WaitedForKind};

/// The real-time limit of a transition that gives none of its own in a net
/// that gives no default: five minutes. See
/// [`TransitionBuilder::real_time_limit`].
pub const DEFAULT_REAL_TIME_LIMIT: std::time::Duration = std::time::Duration::from_secs(300);

/// Routes a returned value along the output arc its type fits; see
/// [`RoutedOutput`] and the [`routing`] module.
pub use petritype_derive::Routed;

/// Wires a transition function's inputs to a net by field name: generates,
/// for a struct with one field per input, the struct of arcs that wires it;
/// see [`Reads`].
pub use petritype_derive::Inputs;

/// Wires a transition function's outputs to a net by field name: generates,
/// for a struct the function returns, the struct of outputs that wires each
/// field to a place; see [`Accepts`].
pub use petritype_derive::Outputs;

/// The `serde_json` this crate was built against, re-exported so that callers
/// of [`Net::json`] need not match its version by hand.
#[cfg(feature = "serde")]
pub use serde_json;

/// What the library's own unit tests share: one firing launched and waited
/// for, its failure the error, built on `fire` and `wait`; and a gate that
/// holds a transition function.
#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::Duration;

    use crate::{Firing, Launch, Net, NetError, Outcome, TransitionId};

    /// One firing launched and waited for, its failure the error.
    pub(crate) trait Waiting {
        /// Fires `transition` and waits for it to land, its failure the
        /// error.
        fn fire_and_wait(&mut self, transition: TransitionId) -> Result<(), NetError>;

        /// Fires the net's choice, here or inside, and waits for it, its
        /// failure the error; `None` when nothing could fire.
        fn fire_choice_and_wait(&mut self) -> Result<Option<Firing>, NetError>;

        /// The transition [`fire_choice_and_wait`](Waiting::fire_choice_and_wait)
        /// fired.
        fn step_one(&mut self) -> Result<Option<TransitionId>, NetError> {
            Ok(self
                .fire_choice_and_wait()?
                .map(|firing| firing.transition()))
        }
    }

    impl Waiting for Net {
        fn fire_and_wait(&mut self, transition: TransitionId) -> Result<(), NetError> {
            let firing = self
                .fire_with(transition, Launch::WAIT)?
                .expect("a named fire launches or is refused");
            ended(&firing)
        }

        fn fire_choice_and_wait(&mut self) -> Result<Option<Firing>, NetError> {
            let Some(firing) = self.fire_with(None, Launch::WAIT)? else {
                return Ok(None);
            };
            ended(&firing)?;
            Ok(Some(firing))
        }
    }

    /// `Ok` for a firing that landed, its failure for one that failed.
    pub(crate) fn ended(firing: &Firing) -> Result<(), NetError> {
        match firing.outcome() {
            Some(Outcome::Failed(failed)) => Err(NetError::FiringFailed(failed.clone())),
            Some(_) => Ok(()),
            None => panic!("{firing:?} has not ended"),
        }
    }

    /// A gate functions wait at until the test opens it, for good; its
    /// clones are the same gate. The integration tests' own is in
    /// `tests/support/gate.rs`.
    #[derive(Clone, Default)]
    pub(crate) struct Gate(Arc<(Mutex<bool>, Condvar)>);

    /// How long a transition function waits at a shut gate before it
    /// panics, so that a test that fails does so rather than hang.
    const PATIENCE: Duration = Duration::from_secs(20);

    impl Gate {
        /// What a transition function calls: waits until the gate is open.
        pub(crate) fn pass(&self) {
            let (open, changed) = &*self.0;
            let open = open.lock().unwrap_or_else(PoisonError::into_inner);
            let (open, waited) = changed
                .wait_timeout_while(open, PATIENCE, |open| !*open)
                .unwrap_or_else(PoisonError::into_inner);
            drop(open);
            assert!(!waited.timed_out(), "the test never opened the gate");
        }

        /// Opens the gate: every transition function waiting there goes on,
        /// and every one that comes later passes at once.
        pub(crate) fn open(&self) {
            let (open, changed) = &*self.0;
            *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
            changed.notify_all();
        }
    }
}
