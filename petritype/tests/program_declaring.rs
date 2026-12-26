//! Declaring a net: its places, arcs, groups, controls and wiring, what is
//! refused as it is built, and what a transition function is lent and gives back.

#[path = "support/every_test_file_is_compiled.rs"]
mod every_test_file_is_compiled;
mod support;

mod a_batch_firing_does_its_transition_several_times;
mod a_hand_made_level_agrees_with_itself;
mod a_level_is_made_in_named_steps;
mod a_level_made_by_hand_keeps_minus_zero_as_zero;
mod a_level_tells_the_tolerance_of_its_place;
mod a_net_has_a_clock;
mod a_net_holds_quantitative_places;
mod a_quantitative_place_is_declared;
mod a_real_place_declares_a_tolerance;
mod a_refusal_names_the_way_to_a_net;
mod a_token_is_in_one_place;
mod a_token_of_a_type_of_no_size_is_one_token;
mod a_token_operation_at_a_quantitative_place_is_refused;
mod a_transition_handle_records_its_net;
mod acyclic_through_subnets;
mod an_amount_is_added_removed_or_set_from_outside;
mod an_arc_that_cancels_what_is_reserved;
mod an_arc_that_moves_an_amount_is_declared;
mod arc_names_and_key_kinds;
mod arcs_and_opt_in_checks;
mod arcs_of_all_sharing_a_room_need_a_binding_function;
mod arcs_sharing_a_place;
mod arity16;
mod controls;
mod declaring_transitions;
mod empty_names;
mod error_names;
mod every_contradiction_of_a_level_made_by_hand_is_told;
mod groups;
mod inhibitor_arcs_and_weights;
mod inner_functions;
mod lending;
mod one_net_among_many;
mod output_arcs;
mod output_arcs_sharing_a_place;
mod passing_on;
mod place_limits;
mod place_limits_reckoned;
mod placement_functions;
mod places_and_tokens;
mod read_arcs;
mod readers_and_takers;
mod readings;
mod refusals;
mod reset_and_survey_arcs;
mod routed_outputs;
mod taking_tokens_out;
mod topology;
mod unwind_safety;
mod where_the_two_libraries_differ;
mod wiring;
