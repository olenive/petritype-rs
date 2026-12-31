//! What the wire tells of a net: its places, arcs, limits, groups, nets inside
//! it, their turns, and what it waits for.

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

mod a_batch_firing_on_the_wire;
mod a_binding_function_on_the_wire;
mod a_net_a_firing_holds_is_in_the_loaded_net_s_tree;
mod a_net_carried_on_the_wire_says_what_it_was_built_with;
mod a_net_served_with_firings_under_way;
mod a_net_that_arrives_is_told_on_the_wire;
mod a_net_with_a_binding_function;
mod a_reach_tells_its_removal_on_the_wire;
mod a_read_arc_names_a_whole_subnet_on_the_wire;
mod a_refused_topology_tells_every_fault;
mod a_token_moved_with_work_inside_on_the_wire;
mod completion_on_the_wire;
mod depot;
mod encapsulated_nets;
mod groups;
mod guards;
mod kiln;
mod place_limits_on_the_wire;
mod priority;
mod subnets;
mod the_held_lines_and_the_state_say_the_same;
mod the_key_quiescent_on_the_wire;
mod the_wire_names_the_firing_that_holds_a_net_something_is_due_in;
mod the_wire_says_that_an_abandoned_function_keeps_a_subnet;
mod the_wire_says_which_firing_holds_the_net_asked;
mod the_wire_says_why_a_run_ended;
mod the_wire_tells_the_level_of_an_amount;
mod the_wire_tells_what_a_net_waits_for;
mod the_wire_tells_who_holds_a_net;
mod turns_on_the_wire;
mod what_the_wire_tells;
