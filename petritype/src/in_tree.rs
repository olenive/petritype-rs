//! A net of a net's tree by its id, wherever it is now: to read
//! ([`Net::net_in_tree`]) and to reach into ([`Net::net_in_tree_scope`]).

use crate::deep::Level;
use crate::error::{NetError, PathStep};
use crate::ids::NetId;
use crate::net::{Net, slot_of};
use crate::place::is_read;

/// A net of a net's tree, as [`Net::net_in_tree`] finds it by its id.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct NetInTree<'a> {
    /// The net, to read. One that a firing holds reads as it stood when the
    /// firing took hold of it: what the firing's transition function writes
    /// into it lands with the firing.
    pub net: &'a Net,
    /// The way down to it from the net asked, as
    /// [`Firing::path`](crate::Firing::path) names it: empty for the net
    /// asked itself. A step through a token that a firing took names the
    /// place it was taken from.
    pub path: Vec<PathStep>,
    /// The ids of the nets on that way, outer to inner, as
    /// [`Firing::nested_ids`](crate::Firing::nested_ids) gives them.
    pub nested_ids: Vec<NetId>,
    /// Whether [`Net::net_in_tree_scope`] is refused, since a firing holds
    /// the net or a net around it: the firing took or reads a token on the
    /// way, or it holds a subnet on the way still
    /// ([`Net::subnet_held_by`]). The function of a firing, abandoned, and a
    /// [`Loan`](crate::Loan) hold what they keep in the same way, a loan until
    /// its net finds it dropped.
    /// [`Net::net_held_by`] names the firings that took or read such a token.
    ///
    /// It judges the way from the net asked. Where a firing of a net around
    /// holds the net asked itself, as it may one that another search gave to
    /// read, this says nothing of it: a net holds no reference to the nets
    /// around it. Ask the outermost net.
    pub held_by_firing: bool,
}

impl Net {
    /// The net whose id is `net`, to read: this net, or a net inside it at
    /// any depth, wherever its token has moved, with the way down to it. A
    /// net in a token that a firing took is found too, and
    /// [`held_by_firing`](NetInTree::held_by_firing) says that no scope lends
    /// it now. `None` where the net is in no place of this net's tree: it is
    /// of another tree, or it has left this one with its token.
    ///
    /// An event names the net it happened in by its id
    /// ([`Event::Nested`](crate::Event::Nested)), and an observer is handed
    /// that net. The id leads to the net later, when the token that carries
    /// it may have moved, where a [`PathStep`] no longer does. Nothing keeps
    /// where each net is: a call looks through the nets of the tree until it
    /// comes to this one.
    ///
    /// Here the town hears that a van's cabin scanned a parcel. The van
    /// drives on, and the program then opens the cabin by its id:
    ///
    /// ```
    /// use std::sync::{Arc, Mutex};
    ///
    /// use petritype::{Event, Lent, Net, NetBuilder, NetId, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let parcels = b.place::<String>("Parcels");
    /// let scanned = b.place::<String>("Scanned");
    /// b.port(parcels);
    /// b.seed(parcels, ["a hat".to_owned()]);
    /// b.transition(
    ///     "Scan",
    ///     (TakeArc::new(parcels).named("parcel"),),
    ///     (scanned.named("scanned").passing_on("parcel"),),
    ///     |parcel: Lent<String>| (parcel.pass_on(),),
    /// )
    /// .inline();
    /// let cabin = b.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let cabins = b.place_nested::<Net>("Cabin");
    /// b.seed(cabins, [cabin]);
    /// b.exposed();
    /// let van = b.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let yard = b.place_nested::<Net>("Yard");
    /// let road = b.place_nested::<Net>("Road");
    /// b.seed(yard, [van]);
    /// b.exposed(); // so that the program may write inside it
    /// let drive = b
    ///     .transition(
    ///         "Drive",
    ///         (TakeArc::new(yard).named("van"),),
    ///         (road.named("driven").passing_on("van"),),
    ///         |van: Lent<Net>| (van.pass_on(),),
    ///     )
    ///     .inline()
    ///     .id();
    /// let mut town = b.build()?;
    ///
    /// let heard: Arc<Mutex<Vec<NetId>>> = Arc::default();
    /// let scans = Arc::clone(&heard);
    /// town.observe(move |event, way, net| {
    ///     if matches!(event, Event::Landed { .. }) && !way.is_empty() {
    ///         scans.lock().unwrap().push(net.id());
    ///     }
    /// });
    /// // The first turns are the town's, whose `Drive` is switched off.
    /// town.switch_off(drive)?;
    /// town.fire(None)?.expect("the cabin's `Scan`");
    /// town.switch_on(drive)?;
    /// town.fire(drive)?;
    ///
    /// let cabin = heard.lock().unwrap()[0];
    /// let found = town.net_in_tree(cabin).expect("in the van, on the road");
    /// assert_eq!(found.path[0].place(), road.id());
    /// assert_eq!(found.net.count(scanned.id()), 1);
    /// assert!(!found.held_by_firing);
    /// town.net_in_tree_scope(cabin, |cabin| cabin.put(parcels, "a kite".to_owned()))?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn net_in_tree(&self, net: NetId) -> Option<NetInTree<'_>> {
        if net == self.id() {
            return Some(NetInTree {
                net: self,
                path: Vec::new(),
                nested_ids: Vec::new(),
                held_by_firing: false,
            });
        }
        let (found, way) = self.find_inside(net, true)?;
        let held_by_firing = self.holds_along(&way);
        let (path, nested_ids) = crate::deep::split(&way);
        Some(NetInTree {
            net: found,
            path,
            nested_ids,
            held_by_firing,
        })
    }

    /// Calls `f` with the net whose id is `net`, mutably: this net, or a net
    /// inside it at any depth, wherever its token has moved.
    ///
    /// It opens the scopes on the way down to that net, one inside the other,
    /// [`subnet_scope`](Net::subnet_scope) for a subnet and
    /// [`nested_scope`](Net::nested_scope) for a net that a token carries, a
    /// token in a subnet's port by way of the subnet. All that they say of
    /// events, turns, holds, threads and encapsulated nets, and of an `f` that
    /// panics, holds here. For this net itself no scope is opened and `f` is
    /// called on it.
    ///
    /// [`net_in_tree`](Net::net_in_tree) has an example.
    ///
    /// # Errors
    ///
    /// With `f` not called: [`NetError::NoSuchNet`] where the net is in no
    /// place of this net's tree; otherwise what the first scope on the way,
    /// from this net inwards, that is refused is refused with.
    /// [`NetError::SubnetHeld`] is of a subnet that a firing holds still,
    /// [`NetError::NoSuchToken`] of a token that a firing took, and
    /// [`NetError::BeingRead`] of one that a firing reads.
    ///
    /// # Panics
    ///
    /// As those scopes do, where `f` puts another net in the place of the one
    /// it was handed.
    pub fn net_in_tree_scope<R>(
        &mut self,
        net: NetId,
        f: impl FnOnce(&mut Net) -> R,
    ) -> Result<R, NetError> {
        if net == self.id() {
            return Ok(f(self));
        }
        let way = self
            .find_way_in_hold(net)
            .ok_or(NetError::NoSuchNet { net })?;
        self.scopes_along(&way, f)
    }

    /// Calls `f` with the net at the end of `way`, inside the scopes of its
    /// levels, one inside the other.
    fn scopes_along<R, F>(&mut self, way: &[Level], f: F) -> Result<R, NetError>
    where
        F: FnOnce(&mut Net) -> R,
    {
        let Some((level, rest)) = way.split_first() else {
            return Ok(f(self));
        };
        match level.step {
            PathStep::Subnet { place } => {
                self.subnet_scope(place, |subnet| subnet.scopes_along(rest, f))?
            }
            PathStep::Token { place, token, .. } => self.nested_scope(place, token, |nets| {
                let found = nets.iter_mut().find(|(_, inner)| inner.id() == level.id);
                let asked = rest.last().unwrap_or(level).id;
                let (_, inner) = found.ok_or(NetError::NoSuchNet { net: asked })?;
                inner.scopes_along(rest, f)
            })?,
        }
    }

    /// Whether a scope on `way`, a way down from this net, is refused.
    fn holds_along(&self, way: &[Level]) -> bool {
        let mut at = self;
        for level in way {
            let held = match &level.step {
                PathStep::Subnet { place } => at.subnet_held_by(*place).is_some(),
                PathStep::Token { place, token, .. } => slot_of(&at.places, *place)
                    .and_then(|slot| Some(is_read(&slot.tokens[slot.position(*token)?].1)))
                    .unwrap_or(true),
            };
            if held {
                return true;
            }
            let Some(next) = at.step_into(&level.step) else {
                return true;
            };
            at = next;
        }
        false
    }
}
