//! Firings on the wire: a started net and its turns, tries, timings, async
//! functions, cancels, and how each firing ends.

#[path = "../../petritype/tests/support/executors.rs"]
#[allow(dead_code)]
mod executors;
#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;
#[path = "../examples/parcel_runner/nets.rs"]
#[allow(dead_code)]
mod nets;
#[path = "common/served.rs"]
#[allow(dead_code)]
mod served;
#[path = "common/why.rs"]
#[allow(dead_code)]
mod why;

mod a_catch_up_of_the_runners_own_tells_a_refused_thread;
mod a_failure_that_returned_stops_the_run_before_a_request_is_served;
mod a_firing_inside_on_the_wire;
mod a_firing_inside_with_no_transition_function_is_told_as_an_inline_one;
mod a_key_that_fails_where_another_failure_stops_the_run;
mod a_net_inside_with_a_function_of_its_own_wakes_the_runner;
mod a_parameter_set_on_the_wire_works_a_wait_out_again;
mod a_restored_net_s_firings_go_on_by_its_counts_on_the_wire;
mod a_started_net_fires_what_a_hold_its_turn_ended_lets_launch;
mod a_started_net_fires_what_comes_due_as_its_turn_looks;
mod a_started_net_launches_no_try_after_a_failure_that_stops_it;
mod a_started_net_launches_nothing_past_its_until;
mod a_started_net_looks_again_as_a_firing_takes_hold_of_a_net_inside;
mod a_started_net_s_turn_tells_enabled_once;
mod a_started_net_that_stops_at_its_until_names_what_it_left_due;
mod a_started_net_wakes_for_what_is_due_whatever_is_in_flight;
mod a_try_due_that_gets_no_thread_on_the_wire;
mod a_turn_answers_what_its_landing_completed_before_the_net_stops;
mod a_turn_that_lands_a_failure_as_it_fires_stops_on_it;
mod an_async_function_let_go_of_past_its_limit_on_the_wire;
mod async_on_the_wire;
mod firings;
mod how_a_firing_ends_whoever_ends_it_and_whoever_lands_it;
mod notes_on_the_wire;
mod real_time_limits;
mod reserved_then_launched;
mod the_runner_waits_for_a_due_try_that_waits_for_a_thread;
mod the_runner_wakes_at_once_for_a_try_its_call_left;
mod the_wire_says_how_much_launched_before_an_error;
mod the_wire_says_that_a_firing_is_between_tries;
mod the_wire_says_whether_a_firing_s_cancel_was_asked;
mod the_wire_tells_everything_an_advance_would_pass;
mod the_wire_tells_how_long_a_function_took;
mod the_wire_tells_how_often_running_has_changed;
mod the_wire_tells_of_the_amounts_a_firing_moves;
mod the_wire_tells_the_clock;
mod the_wire_tells_the_timing;
mod tries_on_the_wire;
