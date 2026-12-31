//! A duplicate of a net: [`Net::duplicate`] (`rules/from-outside.md` 15,
//! DESIGN §6.6, `serde` feature).
//!
//! A net of a template is built again by it, and a net that no template built
//! is made from the definition of the one it copies, with the designer's
//! functions shared. The rest is one for both: the marking goes across token
//! by token, each in its saved form or by its type's
//! [`Nested::duplicate`](crate::Nested::duplicate), and then what a save gives
//! beside the marking, and the clock.
//!
//! The functions of a net, and the program, hold handles of the net it was
//! declared as. So a duplicate is of its original's [family](Family), and a
//! net takes every handle of its family, as a place, a transition or an arc of
//! its own ([`Takes`](crate::ids::Takes)).

use serde_json::Value;

use crate::clock::{Clock, NetClock};
use crate::error::{CommandError, NetError};
use crate::ids::{FiringId, PlaceId};
use crate::index::KeyIndex;
use crate::load::Form;
use crate::marking::landed;
use crate::net::Net;
use crate::param::{param_slot, param_slot_index};
use crate::place::{ErasedToken, PlaceSlot, Subnet, exclusive};
use crate::quantity_place::AnyAmount;
use crate::template::{BoxedError, build_stamped, in_a_save, landed_counts};
use crate::transition::{Counts, TransitionSlot};

/// The marking of a net on its way into a copy of it, by the index of each
/// place.
pub(crate) struct Copied<'n>(pub(crate) Vec<CopiedPlace<'n>>);

/// What goes into one place of the copy.
pub(crate) enum CopiedPlace<'n> {
    Tokens(Vec<CopiedToken<'n>>),
    Number(AnyAmount),
    Subnet(Copied<'n>),
    /// Of a port's place: its tokens go in with its subnet.
    Window,
}

/// One token on its way into a copy.
pub(crate) enum CopiedToken<'n> {
    /// The saved form of the token beside it.
    Saved(Value, &'n ErasedToken),
    /// Copied by its type's own `duplicate`.
    Copied(ErasedToken),
}

impl Net {
    /// A copy of this net, as a save and a restore of it would give it: a new
    /// net with this one's marking, parameters, switches and counts.
    ///
    /// A net of a template is built again by it: a `Net` cannot be cloned, and
    /// an airborne transition function is not even in it, but the factory
    /// that built it can be called again, and the rest is data. The factory
    /// is given the [`Params`](crate::Params) it was given first, with the
    /// value every parameter had as this net was built over them
    /// ([`param_built_with`](Net::param_built_with)), so that the copy has
    /// this net's shape. The copy of a net that no template built is made from
    /// this net's own definition, and shares the designer's functions with it:
    /// its guards, filters, priorities and timings, its binding, transition and
    /// placement functions, its keys, styles and controls. So what such a
    /// function keeps for itself, a counter in an `Arc`, is one for both.
    ///
    /// Then the marking goes across, every parameter value is cloned across,
    /// and every switch, each transition's landed and failed
    /// [counts](Net::counts), its launched their sum as for a save, the [label
    /// limit](Net::label_limit) and [whether the nets of each place are
    /// autonomous](Net::set_autonomous) are copied. The [tie-break](Net::tie_break) and
    /// the [selector](crate::NetBuilder::selector) are the definition's. A copy
    /// starts its round robin and its turns afresh.
    ///
    /// Every place must be serializable, since a token crosses in its saved
    /// form. One that carries nets does so too where a template built this net
    /// and every net in it, its inner nets rebuilt by the templates of the
    /// copy's [`templates`](Net::templates) or of any registry in
    /// [scope](crate::Templates::scope), as an import would; and otherwise it
    /// is copied by its type's [`Nested::duplicate`](crate::Nested::duplicate).
    ///
    /// A [subnet place](crate::NetBuilder::subnet_place)'s subnet is part
    /// of the net, and is copied with it, at every depth, whether or not a
    /// template built it.
    ///
    /// The copy is a new net: a new [`NetId`](crate::NetId), fresh token
    /// ids, an empty log, no observer, a clock of its own, a copy of this
    /// one's, and its change counters at zero, at every level. Its
    /// next firing is numbered one more than the highest number this net has
    /// given, and so in each net inside it by its own ([`FiringId`]). Changing
    /// one changes nothing in the other. A firing reserved or in flight here,
    /// its transition function still running included, is not in it, and its
    /// number is not given again: its tokens are in their
    /// places, a token that carries nets with its nets as they were before
    /// the transition function wrote into them. It is what
    /// [`Nested::duplicate`](crate::Nested::duplicate) is for a `Net`, and
    /// what a token type's own `duplicate` calls for each net it owns.
    ///
    /// # Handles
    ///
    /// The copy takes every handle this net takes, a
    /// [`PlaceRef`](crate::PlaceRef), a [`QuantityRef`](crate::QuantityRef), a
    /// [`TransitionId`](crate::TransitionId), an
    /// [`OutputArcRef`](crate::OutputArcRef) or a
    /// [`Command`](crate::Command) made with one, and a handle means the place,
    /// the transition or the arc of whichever net it is given to:
    /// `copy.put(inbox, letter)` puts the letter in the copy's `Inbox`. So the
    /// controls and the placement functions of the copy act on the copy. This
    /// net takes the copy's handles as well, and so does a copy of either. A
    /// handle of any other net is refused as before, one built by the same
    /// code, or restored from this net's save, among them.
    ///
    /// Of a net of a template it is so where the factory declares the same
    /// again: each place, transition and arc under the same name, in the same
    /// order, the places of the same types. The copy that a factory builds
    /// otherwise takes its own handles alone.
    ///
    /// ```
    /// use petritype::NetBuilder;
    /// use petritype::control::{Control, Value};
    ///
    /// let mut b = NetBuilder::new();
    /// let queue = b.place::<String>("Queue");
    /// b.serializable(queue);
    /// b.exposed();
    /// b.control(Control::button("clear", "Clear", move |_, _| {
    ///     Ok(Some(petritype::Command::set_tokens(queue, [])))
    /// }));
    /// let mut net = b.build()?;
    /// net.put(queue, "Ada".to_owned());
    ///
    /// let mut copy = net.duplicate()?;
    /// assert_eq!(copy.export_marking()?, net.export_marking()?);
    /// assert_eq!(copy.state_counter(), 0);
    /// copy.press("clear", Value::None)?;
    /// copy.put(queue, "Bram".to_owned());
    /// copy.put(queue, "Cato".to_owned());
    /// assert_eq!((copy.count(queue.id()), net.count(queue.id())), (2, 1), "independent");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Every reason the marking does not cross, in the order of the places:
    /// [`NetError::NotSerializable`] for a place that is not marked,
    /// [`NetError::CannotSerialize`] for a token with no saved form,
    /// [`NetError::CannotDuplicate`] for one its type does not copy
    /// ([`NetError::NotDuplicable`]) and [`NetError::CannotSaveSubnet`] for a
    /// subnet with such a reason. Then the reasons the copy does not take a
    /// token, a key of it that cannot be read say; of a net of a template
    /// within a [`NetError::RebuildFailed`], which is also what a factory gives
    /// that fails this time or builds a net with another value of a
    /// parameter than this one was built with.
    pub fn duplicate(&self) -> Result<Net, NetError> {
        let copied = self.copied_marking()?;
        let Some(stamp) = &self.stamp else {
            let mut copy = self.copy_of_the_definition();
            // It stands in no subnet place, wherever this net stands.
            copy.reached_around.clear();
            let decoded = copy.judge_copied(copied);
            let decoded = decoded.map_err(NetError::first_of_a_copy)?;
            copy.fill_as(self, decoded);
            return Ok(copy);
        };
        let rebuild = |source: BoxedError| NetError::RebuildFailed {
            template: stamp.name.clone(),
            source,
        };
        let built_with = self.wire_params(|slot| &slot.built_with);
        let mut given = stamp.params.clone();
        given.extend(built_with.map_err(|error| rebuild(error.into()))?);
        let mut copy = build_stamped(&stamp.name, &stamp.factory, &given).map_err(rebuild)?;
        // As a restore of a save holds it.
        let otherwise = copy.built_with_another(true, |slot| {
            let own = param_slot(&self.params, &slot.name)?;
            (own.type_id == slot.type_id).then(|| ErasedToken::clone(&own.built_with))
        });
        if let Some(otherwise) = otherwise {
            return Err(rebuild(otherwise.into()));
        }
        copy.forget_firings();
        let decoded = if copy.join_family(self) {
            copy.judge_copied(copied)
        } else {
            // Of another shape, it is given what fits by its name.
            copy.judge_load(&Form::of_marking(&self.export_marking()?))
        };
        let decoded =
            decoded.map_err(|reasons| rebuild(CommandError::first_of_a_load(reasons).into()))?;
        copy.fill_as(self, decoded);
        Ok(copy)
    }

    /// Makes this net, just built, the copy of `original` that has the marking
    /// `decoded`.
    fn fill_as(&mut self, original: &Net, decoded: crate::load::DecodedForm) {
        self.load(decoded, |copy| {
            copy.copy_settings(original);
            // A clock of its own, a copy of the one the net goes by, which
            // the nets inside the duplicate go by, and the net's horizon.
            copy.clock.take_copy_of(&original.clock);
            copy.share_clock_in_subnets();
            // What it waits for starts over on that clock.
            copy.restart_waits();
            copy.forget_setup();
        });
        // Nor does its record hold that it was loaded.
        self.forget_setup();
    }

    /// Makes this net, just built by the template that built `original`, one of
    /// its family, and each subnet one of that of the original's subnet; whether
    /// that is so of each. One that does not declare the same as its original
    /// stays a family of its own, since a handle of the one might name another
    /// place of the other.
    fn join_family(&mut self, original: &Net) -> bool {
        let same = self.declares_the_same_as(original);
        if same {
            self.takes.join(original.family());
        }
        let mut all = same;
        for (slot, theirs) in self.places.iter_mut().zip(&original.places) {
            if let (Some(own), Some(theirs)) = (&mut slot.subnet, &theirs.subnet) {
                all &= own.net.join_family(&theirs.net);
            }
        }
        all
    }

    /// [`join_family`](Net::join_family) of a net restored from the save of
    /// `original`, and of each net its tokens carry, at any depth.
    fn join_families_within(&mut self, original: &Net) {
        self.join_family(original);
        for (slot, theirs) in self.places.iter_mut().zip(&original.places) {
            if let (Some(own), Some(theirs)) = (&mut slot.subnet, &theirs.subnet) {
                own.net.join_families_within(&theirs.net);
            }
            let same = slot.meta.nested.is_some() && slot.meta.type_id == theirs.meta.type_id;
            if !same || slot.meta.window.is_some() {
                continue;
            }
            for (at, (_, theirs)) in landed(theirs).enumerate() {
                if let Some((_, own)) = slot.tokens.get_mut(at) {
                    join_carried(slot.meta.nested, own, theirs);
                }
            }
        }
    }

    /// Whether each place, transition and arc of this net has its like in
    /// `other`, of the same name and type and in the same order: whether a
    /// handle of the one is a true handle of the other.
    fn declares_the_same_as(&self, other: &Net) -> bool {
        fn place(slot: &PlaceSlot) -> impl PartialEq + use<'_> {
            let meta = &slot.meta;
            let kind = (meta.quantity, meta.subnet, meta.nested.is_some());
            (&meta.name, meta.type_id, kind, meta.window)
        }
        fn transition(slot: &TransitionSlot) -> impl PartialEq + use<'_> {
            let inputs: Vec<_> = (slot.inputs.iter())
                .map(|(place, kind)| (place, kind.does))
                .collect();
            let amounts: Vec<_> = (slot.amounts.iter())
                .flat_map(|amounts| &amounts.arcs)
                .map(|arc| (&arc.name, arc.place, arc.does))
                .collect();
            let outputs = (&slot.outputs, &slot.output_names);
            (&slot.name, inputs, &slot.input_names, outputs, amounts)
        }
        self.places
            .iter()
            .map(place)
            .eq(other.places.iter().map(place))
            && (self.transitions.iter().map(transition))
                .eq(other.transitions.iter().map(transition))
    }

    /// A net with this one's definition and none of its marking, in every
    /// subnet too: the designer's functions shared, everything that goes on in
    /// the net afresh.
    fn copy_of_the_definition(&self) -> Net {
        let places: Vec<PlaceSlot> = self.places.iter().map(place_of_a_copy).collect();
        let transitions: Vec<_> = (self.transitions.iter())
            .map(TransitionSlot::of_a_copy)
            .collect();
        let params = self.params.clone();
        let kept = crate::kept::Kept::new(&places, &transitions, &params, &self.criteria);
        let takes = self.takes.of_a_copy();
        Net {
            id: takes.own(),
            takes,
            places,
            transitions,
            params,
            kept,
            next_token_id: 0,
            next_firing: FiringId::FIRST,
            topology_counter: 0,
            state_counter: 0,
            selector: self.selector.clone(),
            tie_break: self.tie_break,
            // The original's is copied over it as the copy is filled.
            clock: NetClock::new(&Clock::default(), Default::default()),
            thread_starter: crate::firing::start_thread,
            wake: None,
            wake_lent: None,
            last_pick: None,
            last_turn: None,
            holds: Vec::new(),
            held_still: None,
            lent_by: None,
            names: crate::runs_inside::KeptNames::default(),
            resettable: self.resettable,
            exposed: self.exposed,
            held: None,
            shield: None,
            inside: false,
            abandoned: Vec::new(),
            unreleased: Vec::new(),
            loaned: Vec::new(),
            elsewhere: Vec::new(),
            copied_under_way: false,
            copied_completion: None,
            around: None,
            label_limit: self.label_limit,
            observation: crate::observe::Observation::default(),
            controls: self.controls.clone(),
            criteria: self.criteria.clone(),
            groups: self.groups.clone(),
            index: KeyIndex::new(),
            keys_due: crate::one_call::KeysDue::default(),
            failed_beside: Vec::new(),
            own_change: Default::default(),
            landing_took: None,
            holds_nets: self.holds_nets,
            waits_for_nets: self.waits_for_nets.clone(),
            reached_around: self.reached_around.clone(),
            stand_in: self.stand_in,
            stamp: self.stamp.clone(),
            templates: self.templates.clone(),
        }
    }

    /// This net's marking for a copy of it, a firing under way as never made;
    /// or every reason a place's does not cross.
    fn copied_marking(&self) -> Result<Copied<'_>, NetError> {
        let mut copied = Vec::with_capacity(self.places.len());
        let mut refused = Vec::new();
        for (index, slot) in self.places.iter().enumerate() {
            let (place, name) = (PlaceId(index as u32), &slot.meta.name);
            copied.push(if slot.meta.window.is_some() {
                CopiedPlace::Window
            } else if let Some(subnet) = &slot.subnet {
                match subnet.net.copied_marking() {
                    Ok(marking) => CopiedPlace::Subnet(marking),
                    Err(source) => {
                        refused.push(NetError::CannotSaveSubnet {
                            place,
                            name: name.clone(),
                            source: source.into(),
                            also: Box::default(),
                        });
                        CopiedPlace::Window
                    }
                }
            } else if let Some(quantity) = slot.quantity.as_deref() {
                CopiedPlace::Number(quantity.saved())
            } else {
                CopiedPlace::Tokens(self.copied_tokens(place, slot, &mut refused))
            });
        }
        NetError::first_of(refused)?;
        Ok(Copied(copied))
    }

    /// The tokens of `slot`, that of `place`, for a copy of this net; each
    /// reason one does not cross is added to `refused`.
    fn copied_tokens<'n>(
        &self,
        place: PlaceId,
        slot: &'n PlaceSlot,
        refused: &mut Vec<NetError>,
    ) -> Vec<CopiedToken<'n>> {
        let name = &slot.meta.name;
        let Some(to_json) = slot.meta.to_saved_json else {
            refused.push(NetError::NotSerializable {
                place,
                name: name.clone(),
                also: Box::default(),
            });
            return Vec::new();
        };
        let mut tokens = Vec::new();
        for (token, value) in landed(slot) {
            // A saved form is brought back by templates alone.
            let by_its_type = slot.meta.nested.filter(|nested| {
                let nets = (nested.nets)(&**value);
                self.stamp.is_none() || !nets.iter().all(|(_, net)| net.is_built_by_templates())
            });
            let copied = match by_its_type {
                Some(nested) => (nested.duplicate)(&**value)
                    .map(CopiedToken::Copied)
                    .map_err(|source| NetError::CannotDuplicate {
                        place,
                        name: name.clone(),
                        token,
                        source: Box::new(source),
                        also: Box::default(),
                    }),
                None => in_a_save(|| to_json(&**value))
                    .map(|form| CopiedToken::Saved(form, value))
                    .map_err(|source| NetError::CannotSerialize {
                        place,
                        name: name.clone(),
                        token,
                        source,
                        also: Box::default(),
                    }),
            };
            match copied {
                Ok(copied) => tokens.push(copied),
                Err(why) => refused.push(why),
            }
        }
        tokens
    }

    /// Whether a template built this net and every net inside it, at any
    /// depth, those of the tokens its firings took among them.
    fn is_built_by_templates(&self) -> bool {
        self.stamp.is_some()
            && self.places.iter().all(|slot| {
                let subnet = slot.subnet.as_deref();
                subnet.is_none_or(|subnet| subnet.net.is_built_by_templates())
                    && slot.meta.nested.is_none_or(|nested| {
                        slot.meta.window.is_some()
                            || landed(slot).all(|(_, value)| {
                                let nets = (nested.nets)(&**value);
                                nets.iter().all(|(_, net)| net.is_built_by_templates())
                            })
                    })
            })
    }

    /// What a duplicate takes from the net it copies beyond the marking, here
    /// and in every subnet: every parameter value, every switch and count, the
    /// number of the next firing, whether each place's nets are autonomous, the label limit and the
    /// tie-break.
    ///
    /// A duplicate of a factory that built something else this time keeps what
    /// still fits.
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
        self.next_firing = original.next_firing;
        for slot in original.places.iter().filter(|slot| slot.meta.holds_nets()) {
            if let Some(place) = self.place_named(&slot.meta.name) {
                let meta = &mut self.places[place.0 as usize].meta;
                if meta.holds_nets() {
                    meta.autonomous = slot.meta.autonomous;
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
}

/// Makes each net of `own`, a token read back from the saved form of `theirs`,
/// one of the family of the net it is a copy of, at any depth.
pub(crate) fn join_carried(
    nested: Option<crate::nested::NestedVtable>,
    own: &mut ErasedToken,
    theirs: &ErasedToken,
) {
    let (Some(nested), Some(own)) = (nested, exclusive(own)) else {
        return;
    };
    let originals = (nested.nets)(&**theirs);
    for (name, net) in (nested.nets_mut)(own) {
        if let Some((_, original)) = originals.iter().find(|(theirs, _)| *theirs == name) {
            net.join_families_within(original);
        }
    }
}

/// The place of `slot` as a copy of its net has it, with no token and no number
/// yet.
fn place_of_a_copy(slot: &PlaceSlot) -> PlaceSlot {
    let subnet = slot.subnet.as_deref().map(|subnet| {
        Box::new(Subnet {
            net: subnet.net.copy_of_the_definition(),
            through: subnet.through.clone(),
        })
    });
    let mut copy = PlaceSlot::new(slot.meta.clone(), subnet);
    if slot.meta.nested.is_some() {
        copy.tokens.carries_nets();
    }
    copy.quantity = (slot.quantity.as_deref()).map(|quantity| Box::new(quantity.of_a_copy()));
    copy
}

impl TransitionSlot {
    /// This transition as a copy of its net has it: its definition, its
    /// functions shared, with no firing and nothing counted.
    fn of_a_copy(&self) -> TransitionSlot {
        TransitionSlot {
            name: self.name.clone(),
            shared_name: std::sync::Arc::clone(&self.shared_name),
            inputs: self.inputs.clone(),
            input_names: self.input_names.clone(),
            shared: self.shared.clone(),
            filters: self.filters.clone(),
            repeats_a_filter: self.repeats_a_filter,
            reaches: self.reaches.clone(),
            reach_rules: self.reach_rules.clone(),
            reach_room: self.reach_room,
            reach_removes: self.reach_removes,
            cancels_reserved: self.cancels_reserved.clone(),
            at_least: self.at_least.clone(),
            at_most: self.at_most.clone(),
            capped: self.capped,
            chosen_by_binding_function: self.chosen_by_binding_function.clone(),
            whole: self.whole.clone(),
            params: self.params.clone(),
            param_names: self.param_names.clone(),
            args: self.args.clone(),
            outputs: self.outputs.clone(),
            output_names: self.output_names.clone(),
            output_counts: self.output_counts.clone(),
            passes_on: self.passes_on.clone(),
            output_rules: self.output_rules.clone(),
            amounts: self.amounts.clone(),
            limited: self.limited,
            frees_room: self.frees_room,
            frees_levels: self.frees_levels,
            tells_subnets: self.tells_subnets,
            function: self.function.clone(),
            flights: Vec::new(),
            auto_concurrency: self.auto_concurrency,
            batch: self.batch,
            per_thread: self.per_thread,
            counts: Counts::default(),
            guard: self.guard.clone(),
            placement_function: self.placement_function.clone(),
            binding_function: self.binding_function.clone(),
            binding: self.binding.clone(),
            pins: self.pins.clone(),
            asked: self.asked.clone(),
            priority: self.priority.clone(),
            priority_asked: self.priority_asked.clone(),
            switched_on: self.switched_on,
            group: self.group,
            inline: self.inline,
            waits_for_launch: self.waits_for_launch,
            real_time_limit: self.real_time_limit,
            external: self.external.clone(),
            timing: self.timing.clone(),
            net_time_deadline: self.net_time_deadline.clone(),
            tries: self.tries,
            wait_between_tries: self.wait_between_tries.clone(),
            switched_off_when_failed: self.switched_off_when_failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::priority::{Offered, Selector};
    use crate::timing::Timing;
    use crate::{Lent, Net, NetBuilder, Outcome, ReadArc, TakeArc};
    use std::time::Duration;

    /// A net with what a definition may hold: a subnet reached through its
    /// port, by an arc that reaches into the nets it takes, a selector, and
    /// transitions with every setting of their own.
    fn rich() -> Net {
        let mut inner = NetBuilder::new();
        let bay = inner.place_nested::<Net>("Bay");
        inner.serializable(bay);
        inner.port(bay);

        let mut b = NetBuilder::new();
        let left = b.group("Left");
        let queue = b.place::<u32>("Queue");
        let done = b.place::<u32>("Done");
        for place in [queue, done] {
            b.serializable(place);
        }
        b.capacity(done, 9);
        b.in_group(left, queue);
        b.param("least", 1_u32);
        b.seed(queue, [1, 2]);
        let dock = b.subnet_place("Dock", inner.build().unwrap());
        let bay = b.port_of::<Net>(dock, "Bay");
        b.transition(
            "Service",
            (TakeArc::new(bay).reaching(["Seats"]).named("car"),),
            (bay.named("car").passing_on("car"),),
            |car: Lent<Net>| (car.pass_on(),),
        )
        .timing(Timing::after(Duration::from_secs(1)));
        b.transition(
            "First",
            (TakeArc::new(queue).named("n"),),
            (done.named("n"),),
            |n: Lent<u32>| (*n,),
        )
        .inline();
        b.transition(
            "Second",
            (
                TakeArc::new(queue).named("n"),
                ReadArc::new(queue).named("seen"),
            ),
            (done.named("n"),),
            |n: Lent<u32>, _: &u32| (*n,),
        )
        .inline()
        .tries(4)
        .wait_between_tries(Timing::after(Duration::from_secs(2)))
        .switched_off_when_failed(true)
        .real_time_limit(Duration::from_secs(5))
        .group(left);
        b.selector(Selector::function("last", (), |offered: &[Offered]| {
            offered.last().map(|each| each.transition)
        }));
        b.exposed();
        b.resettable();
        b.build().unwrap()
    }

    #[test]
    fn a_copy_of_a_definition_has_all_of_it() {
        let net = rich();
        let copy = net.duplicate().unwrap();
        assert_eq!(copy.topology(), net.topology());
        for (own, copied) in net.transitions.iter().zip(&copy.transitions) {
            assert_eq!(format!("{copied:?}"), format!("{own:?}"));
        }
        for (own, copied) in net.places.iter().zip(&copy.places) {
            assert_eq!(format!("{:?}", copied.meta), format!("{:?}", own.meta));
            if let (Some(own), Some(copied)) = (&own.subnet, &copied.subnet) {
                assert_eq!(copied.through, own.through);
                assert!(!own.net.reached_around.is_empty(), "the arc has no most");
                let told = |net: &Net| format!("{:?}", net.reached_around);
                assert_eq!(told(&copied.net), told(&own.net));
                // Alone it stands in no subnet place.
                let alone = own.net.duplicate().unwrap();
                assert!(alone.reached_around.is_empty());
            }
        }
        assert_eq!(copy.resettable, net.resettable);
        assert_eq!(copy.holds_nets, net.holds_nets);
        assert_eq!(copy.waits_for_nets, net.waits_for_nets);
    }

    /// The selector of the copy chooses, and by the copy's own handles.
    #[test]
    fn the_functions_of_a_definition_are_shared() {
        let mut copy = rich().duplicate().unwrap();
        let fired = copy.fire(None).unwrap().expect("two are enabled");
        assert_eq!(copy.transition_name(fired.transition()), "Second");
        assert!(matches!(fired.outcome(), Some(Outcome::Landed { .. })));
    }
}
