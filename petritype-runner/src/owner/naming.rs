//! The nets the core's text names by id, named as the wire names them
//! (since 2026-11-30): the text of a failed firing, which the core writes
//! with the names this runner gives it
//! ([`Net::drain_events_naming`](petritype::Net::drain_events_naming)), and
//! a choice that could not be made.

use std::collections::HashMap;

use petritype::{Event, NetId, NetMention, StepError};

use crate::errors::WireNet;

use super::address::find;
use super::{Inner, Loaded};

impl Loaded {
    /// Every event the loaded net has logged, drained, the text of each
    /// failure in this runner's words: each net it names as the wire names
    /// it, and each place and transition by its name alone. Read before the
    /// records of the nets it names are pruned.
    pub(super) fn drain_named(&mut self) -> Vec<Event> {
        let (loaded, name, inner) = (self.net.id(), self.name, &self.inner);
        self.net.drain_events_naming(|mention| {
            let (first, again) = wire_of(mention, (loaded, name), inner).phrases();
            if mention.again { again } else { first }
        })
    }

    /// For an inner net the runner keeps a record of, or finds in the
    /// marking, the template that built it as far as it is known; `None`
    /// for a net it knows nothing of.
    fn template_of(&self, id: NetId) -> Option<Option<String>> {
        if let Some(Some(template)) = self.inner.get(&id).map(|inner| &inner.template) {
            return Some(Some(template.clone()));
        }
        find(&self.net, |net| net.id() == id)
            .map(|(_, net)| net.template().map(str::to_owned))
            .or_else(|| self.inner.contains_key(&id).then_some(None))
    }

    /// The text of a step that fired nothing: a choice that could not be
    /// made names each transition by its name alone, and, made in an inner
    /// net, that net as the wire does
    /// ([`petritype::SelectionFailed::message_naming`]); any other is the
    /// error's `Display`.
    pub(super) fn step_text(&self, error: &StepError) -> String {
        let Some(failed) = error.selection() else {
            return error.to_string();
        };
        let net = match failed.nested_id() {
            Some(id) => match self.template_of(id) {
                Some(template) => WireNet::Inner {
                    template,
                    nested_id: id,
                },
                None => WireNet::NotLoaded { template: None },
            }
            .to_string(),
            // The loaded net's own choice names no net.
            None if failed.path.is_empty() => String::new(),
            None => return error.to_string(),
        };
        failed.message_naming(&net)
    }
}

/// The text of the `Failed` that `event` is, or wraps at any depth.
pub(super) fn failed_text(event: &Event) -> Option<&str> {
    match event {
        Event::Failed { error, .. } => Some(error),
        Event::Nested { event, .. } | Event::Subnet { event, .. } => failed_text(event),
        _ => None,
    }
}

/// The net `mention` is of, as the wire names it: the loaded net, `loaded`
/// by its id and its name; an inner net the runner keeps a record of in
/// `inner`, one the firing that failed held or took; or else a net that is
/// not loaded, built by a template when the core's name for it is not its
/// id's.
fn wire_of(
    mention: NetMention<'_>,
    loaded: (NetId, &'static str),
    inner: &HashMap<NetId, Inner>,
) -> WireNet {
    let Some(id) = mention.id else {
        return match mention.name {
            Some(core) => WireNet::not_loaded(core, None),
            None => WireNet::NotLoaded { template: None },
        };
    };
    if id == loaded.0 {
        return WireNet::Loaded(loaded.1);
    }
    let own = format!("{id:?}");
    let core = mention.name.unwrap_or(&own);
    match inner.get(&id) {
        Some(record) => WireNet::Inner {
            template: record
                .template
                .clone()
                .or_else(|| (core != own).then(|| core.to_owned())),
            nested_id: id,
        },
        None => WireNet::not_loaded(core, Some(id)),
    }
}
