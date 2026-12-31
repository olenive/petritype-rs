//! Saving, loading and duplicating a net, and its JSON.

mod support;

#[cfg(feature = "serde")]
mod a_duplicate_is_refused_where_a_key_cannot_be_read;
mod a_load_is_whole_before_anyone_is_told;
mod a_net_comes_back_with_the_shape_it_was_built_with;
#[cfg(feature = "serde")]
mod a_net_no_template_built_is_duplicated;
#[cfg(feature = "serde")]
mod a_net_no_template_built_is_saved;
#[cfg(feature = "serde")]
mod a_net_with_a_quantitative_place_is_loaded;
#[cfg(feature = "serde")]
mod a_net_with_a_quantitative_place_is_saved_and_duplicated;
mod a_parameter_is_data_that_can_be_saved;
mod a_refused_save_tells_every_reason;
mod a_save_keeps_which_nets_are_driven;
mod a_saved_form_gives_every_parameter_and_switch;
#[cfg(feature = "serde")]
mod a_saved_form_is_loaded_into_a_net_that_lives;
mod a_saved_token_comes_back_as_it_was;
mod a_token_may_be_a_real_that_is_not_a_number;
mod a_token_of_an_enum_in_another_form_says_which_it_takes;
mod a_token_that_does_not_decode_tells_the_other_reasons;
mod import_in_flight;
mod json_form;
mod json_is_read_strictly;
mod parameters_and_snapshots;
mod saving_and_duplicating;
mod subnet_saving;
mod what_the_wire_tells;
