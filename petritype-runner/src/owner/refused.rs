//! What a write refused for one reason or several answers (PROTOCOL.md §3):
//! an `inject`'s, or the command's a press gave. The code is the first
//! reason's, the message says each, and `data.also` tells every other.
//!
//! The library tells each reason it meets. Two it cannot meet are the
//! runner's own: a token that does not decode, and a net a firing holds,
//! which no scope of the library's lends. The runner reads such a net, and
//! so tells its other reasons too.

use petritype::{Holder, Net, NetError, NetId, NetMention, ReasonKind, told_together};

use crate::errors::{Named, WireNet, write_code};
use crate::protocol::{ErrorCode, OtherReason, RefusedWrite};

use super::address::{Found, Level, descend, walk_all_held};
use super::naming::wire_of;
use super::{ErrorData, Loaded, RpcError};

/// Which reasons are the same one several times: the message says the
/// first three of a kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A token that does not decode.
    Unread,
    /// One the library meets.
    Core(ReasonKind),
    /// A firing that holds the net.
    Holder,
}

/// One reason a write is refused for.
#[derive(Debug)]
pub(super) struct Reason {
    kind: Kind,
    code: ErrorCode,
    /// Its words where it leads.
    alone: String,
    /// Its words where it follows another, naming no act.
    follows: String,
}

impl Reason {
    /// A token that does not decode, whose words are the same wherever it
    /// stands: it leads.
    pub(super) fn unread(words: String) -> Reason {
        Reason {
            kind: Kind::Unread,
            code: ErrorCode::InvalidToken,
            alone: words.clone(),
            follows: words,
        }
    }
}

/// The answer to a write refused for `reasons`, at least one, in their
/// order.
pub(super) fn write_refused(reasons: Vec<Reason>) -> RpcError {
    let code = reasons.first().map(|first| first.code.clone());
    let also: Vec<OtherReason> = reasons
        .iter()
        .skip(1)
        .map(|reason| OtherReason {
            code: reason.code.clone(),
            message: reason.follows.clone(),
        })
        .collect();
    let message = told_together(
        reasons
            .into_iter()
            .enumerate()
            .map(|(at, reason)| {
                let words = if at == 0 {
                    reason.alone
                } else {
                    reason.follows
                };
                (reason.kind, words)
            })
            .collect(),
    );
    let data = (!also.is_empty()).then(|| Box::new(ErrorData::Refused(RefusedWrite { also })));
    RpcError {
        data,
        ..RpcError::new(code.expect("a refusal has a reason"), message)
    }
}

impl Loaded {
    /// Each of `reasons`, what the library refused `act` for, a write into
    /// the net `levels` lead to, with every net named as the wire names it.
    pub(super) fn core_reasons<'a>(
        &self,
        act: &str,
        levels: &[Level],
        reasons: impl IntoIterator<Item = &'a NetError>,
    ) -> Vec<Reason> {
        let way = self.way(levels).unwrap_or_else(|| vec![&self.net]);
        let written = way[way.len() - 1];
        let mut around = encapsulated_around(&way).into_iter().map(Net::id);
        // Each firing that holds a subnet is a reason, in the order the net
        // lists them.
        let mut holding = 0;
        reasons
            .into_iter()
            .map(|reason| {
                let (alone, follows) = match reason {
                    NetError::SubnetHeld { place, .. } => {
                        let firings = written
                            .place_named(place)
                            .map(|place| written.holding_subnet(place))
                            .unwrap_or_default();
                        let firing = firings.get(holding).map(|(firing, _)| *firing);
                        holding += 1;
                        let refused = self.port_write_refusal(act, levels, reason);
                        (refused.message, held_subnet(reason, firing, false))
                    }
                    _ => {
                        let nets = match reason {
                            NetError::EncapsulatedNet {
                                why: petritype::EncapsulatedRefusal::Around { .. },
                                ..
                            } => (written.id(), around.next()),
                            _ => (written.id(), None),
                        };
                        let mut name = |net: NetMention<'_>| self.mentioned(net);
                        (
                            reason.reason_naming(false, nets, &mut name),
                            reason.reason_naming(true, nets, &mut name),
                        )
                    }
                };
                Reason {
                    kind: Kind::Core(reason.reason_kind()),
                    code: write_code(reason),
                    alone,
                    follows,
                }
            })
            .collect()
    }

    /// The net `mention` is of, as the wire names it: one of the loaded
    /// net's tree, whoever holds it, by its template and nested id, and any
    /// other as [`wire_of`] says.
    fn mentioned(&self, mention: NetMention<'_>) -> String {
        let loaded = (self.net.id(), self.name);
        let wire = match mention.id.and_then(|id| self.in_the_tree(id)) {
            Some(net) => Named::in_tree(net, loaded).wire().clone(),
            None => wire_of(mention, loaded, &self.inner),
        };
        let (first, again) = wire.phrases();
        if mention.again { again } else { first }
    }

    /// The net `id` of the loaded net's tree, whoever holds it.
    fn in_the_tree(&self, id: NetId) -> Option<&Net> {
        if id == self.net.id() {
            return Some(&self.net);
        }
        walk_all_held(&self.net, &mut |_, _, _, net| {
            (net.id() == id).then_some(net)
        })
    }

    /// Why `act`, a write into the net `found` names, is refused for the
    /// firings that hold that net, each a reason, in the order holders are
    /// listed ([`Net::net_held_by`]); then for those that hold a subnet
    /// still which it is or is inside, the nearest first.
    pub(super) fn holding_reasons(&self, act: &str, found: &Found) -> Vec<Reason> {
        let held = self.net.net_held_by(found.nested_id);
        let holders = held.iter().map(|holder| Reason {
            kind: Kind::Holder,
            code: ErrorCode::HeldByFiring,
            alone: self.held_words(act, found, std::slice::from_ref(holder)),
            follows: self.holds_words(holder, found.nested_id),
        });
        let net = self.wire_inner(found);
        let at_ports = (0..found.levels.len()).rev().filter_map(|at| {
            let Level::Subnet { place } = found.levels[at] else {
                return None;
            };
            let around = descend(&self.net, &found.levels[..at])?;
            let inside = at + 1 < found.levels.len();
            Some(
                around
                    .holding_subnet(place)
                    .into_iter()
                    .map(|(firing, held)| Reason {
                        kind: Kind::Core(held.reason_kind()),
                        code: ErrorCode::HeldByFiring,
                        alone: super::naming::port_held(act, &net, &held, inside).message,
                        follows: held_subnet(&held, Some(firing), inside),
                    })
                    .collect::<Vec<_>>(),
            )
        });
        holders.chain(at_ports.flatten()).collect()
    }

    /// How the firing `holder` holds the net `held`, in the library's words.
    fn holds_words(&self, holder: &Holder, held: NetId) -> String {
        self.in_the_tree(holder.net)
            .and_then(|net| {
                let of = Named::in_tree(net, (self.net.id(), self.name))
                    .wire()
                    .to_string();
                net.holds_net_words(holder.firing, held, &of)
            })
            .unwrap_or_else(|| format!("firing {} holds the net", holder.firing))
    }

    /// The inner net `found` names, as the wire names it.
    pub(super) fn wire_inner(&self, found: &Found) -> WireNet {
        WireNet::Inner {
            template: descend(&self.net, &found.levels)
                .and_then(Net::template)
                .map(str::to_owned),
            nested_id: found.nested_id,
        }
    }
}

/// The encapsulated nets around the last of `way`, the nets from the loaded
/// one down to it, the nearest first.
pub(super) fn encapsulated_around<'a>(way: &[&'a Net]) -> Vec<&'a Net> {
    let around = way.split_last().map_or(&[][..], |(_, around)| around);
    around
        .iter()
        .rev()
        .copied()
        .filter(|net| net.is_encapsulated())
        .collect()
}

/// Why a write is refused by `firing`, which holds a subnet still that the
/// net written to is, or is `inside`, `held` the core's refusal, where it
/// follows another reason.
fn held_subnet(held: &NetError, firing: Option<petritype::FiringId>, inside: bool) -> String {
    let NetError::SubnetHeld {
        place,
        name,
        reserved,
        between_tries,
        ..
    } = held
    else {
        unreachable!("the words of a SubnetHeld: {held}");
    };
    let state = match (reserved, between_tries) {
        (_, true) => "is between tries, until it lands, fails for good or is cancelled",
        (true, false) => "is reserved",
        (false, false) => "is in flight",
    };
    let inside = if inside { ", which it is inside," } else { "" };
    let firing = firing.map_or_else(
        || "a firing".to_owned(),
        |firing| format!("firing {firing}"),
    );
    format!(
        "the subnet of place {place:?}{inside} is held still while {firing} of transition {name:?}, \
         which has an arc on one of its ports, {state}"
    )
}
