//! The requests a host sends: loads, state, tokens given and taken, refusals and
//! errors, and how often a net's functions are asked.

#[path = "../../petritype/tests/support/binding_calls.rs"]
mod binding_calls;
#[path = "../../petritype/tests/support/call_counts.rs"]
mod call_counts;
#[path = "../../petritype/tests/support/every_test_file_is_compiled.rs"]
mod every_test_file_is_compiled;
#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;
#[path = "../examples/parcel_runner/nets.rs"]
#[allow(dead_code)]
mod nets;
#[path = "../../petritype/tests/support/picking_calls.rs"]
mod picking_calls;
#[path = "common/served.rs"]
#[allow(dead_code)]
mod served;

mod a_conformance_net_is_the_same_net_as_its_twins;
mod a_host_looks_at_the_net_reached_alone;
mod a_key_is_not_asked_twice_of_one_state_of_its_net;
mod a_key_of_a_firing_a_request_only_landed;
mod a_key_that_fails_on_the_wire;
mod a_load_refuses_a_parameter_the_net_does_not_declare;
mod a_net_being_replaced_ends_what_waits_in_a_net_a_function_keeps;
mod a_net_being_replaced_launches_no_try;
mod a_net_inside_is_named_as_a_request_addresses_it;
mod a_press_carries_a_value_its_control_can_have;
mod a_press_meets_a_failing_net_function_as_its_command_would;
mod a_refusal_in_a_held_net_names_every_firing_that_holds_it;
mod a_request_asks_a_binding_function_that_picks_these_questions;
mod a_request_asks_a_binding_function_these_questions;
mod a_request_asks_a_designers_function_these_questions;
mod a_request_asks_each_key_once_as_it_ends;
mod a_request_is_answered_whatever_code_of_the_net_panics;
mod a_request_lands_across_the_tree_first;
mod a_request_s_whole_numbers_are_of_64_bits;
mod a_request_that_writes_a_token_asks_each_key_once;
mod a_token_that_would_be_read_as_another_is_not_given;
mod a_viewer_s_driving_requests_are_applied_in_its_order;
mod a_whole_number_past_2_53_is_told_as_it_was_sent;
mod a_whole_number_written_minus_0_is_0;
mod an_amount_is_written_over_the_wire;
mod an_error_after_a_request_s_own_change_takes_its_number;
mod an_error_that_quotes_a_refusal_names_its_nets;
mod an_inject_into_a_held_net_tells_its_other_faults_first;
mod an_inject_of_a_net_that_does_not_load_tells_every_reason;
mod an_internal_error_whose_change_stands_takes_its_number;
mod host;
mod net_names;
mod readers;
mod the_runner_states_its_thread_limit_at_load;
mod the_wire_tells_every_reason_a_write_is_refused_for;
