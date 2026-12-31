//! The harbour and its ship's hold, for the tests of a read arc that names a whole
//! subnet (`rules/nets-inside-nets.md` 5).
//!
//! The harbour has the subnet place `Hold`. Its net has the ports `Hatch` and `Quay`,
//! the place `Crates` and the transition `Stow`, which moves a crate from `Hatch` to
//! `Crates`. It is completed with 3 crates in `Crates`. In the harbour `Sail` reads the
//! whole of `Hold` and takes an order, and `Load` puts a crate from `Lorry` into `Hatch`.
//! Every net is exposed, and the clock is simulated and stands still.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use petritype::{
    Event, Filter, Inside, Lent, Net, NetBuilder, NetId, PlaceId, PlaceRef, ReadArc, SubnetRef,
    TakeArc, TransitionBuilder,
};

use super::van::{Held, NobodyAtHome, still};

pub fn quiescent() -> Filter {
    Filter::equal("quiescent", true)
}

pub fn completed() -> Filter {
    Filter::equal("completed", true)
}

pub fn texts(crates: &[&str]) -> Vec<String> {
    crates.iter().map(|each| (*each).to_owned()).collect()
}

/// The places of a hold.
#[derive(Clone, Copy)]
pub struct InHold {
    pub hatch: PlaceRef<String>,
    pub quay: PlaceRef<String>,
    pub crates: PlaceRef<String>,
}

/// A hold in `b`, so stocked, with no transition and no criterion yet.
pub fn hold_in(b: &mut NetBuilder, stock: [&[&str]; 3]) -> InHold {
    let mut stocked = |name: &str, crates: &[&str]| {
        let place = b.place::<String>(name);
        #[cfg(feature = "serde")]
        b.serializable(place);
        b.seed(place, texts(crates));
        place
    };
    let places = InHold {
        hatch: stocked("Hatch", stock[0]),
        quay: stocked("Quay", stock[1]),
        crates: stocked("Crates", stock[2]),
    };
    b.port(places.hatch);
    b.port(places.quay);
    places
}

/// `Stow`, which passes `held` if it is given and is inline without.
pub fn stow<'b>(
    b: &'b mut NetBuilder,
    places: InHold,
    held: Option<&Held>,
) -> TransitionBuilder<'b> {
    moves(b, "Stow", (places.hatch, places.crates), held)
}

/// `name`, which moves a crate from one place to another and passes `held` if it is
/// given, and is inline without.
pub fn moves<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    (from, to): (PlaceRef<String>, PlaceRef<String>),
    held: Option<&Held>,
) -> TransitionBuilder<'b> {
    let kept = held.cloned();
    let mut declared = b.transition(
        name,
        (TakeArc::new(from).named("crate"),),
        (to.named("crates"),),
        move |one: Lent<String>| {
            kept.iter().try_for_each(Held::pass)?;
            Ok::<_, NobodyAtHome>(((*one).clone(),))
        },
    );
    match held {
        Some(held) => held.declared(&mut declared),
        None => {
            declared.inline();
        }
    }
    declared
}

/// A hold so stocked, with `Stow` inline and the criterion, and what `more` declares.
pub fn hold_with(stock: [&[&str]; 3], more: impl FnOnce(&mut NetBuilder, InHold)) -> Net {
    let mut b = still();
    let places = hold_in(&mut b, stock);
    stow(&mut b, places, None);
    b.completion_criterion(places.crates).at_least(3);
    more(&mut b, places);
    b.build().unwrap()
}

pub fn hold(stock: [&[&str]; 3]) -> Net {
    hold_with(stock, |_, _| {})
}

/// A hold whose `Stow` passes `held`, and which has a firing of it for each crate.
pub fn held_hold(stock: [&[&str]; 3], held: &Held) -> Net {
    let mut b = still();
    let places = hold_in(&mut b, stock);
    stow(&mut b, places, Some(held)).auto_concurrency(2);
    b.build().unwrap()
}

/// The places of a harbour.
#[derive(Clone, Copy)]
pub struct InHarbour {
    pub hold: SubnetRef,
    pub hatch: PlaceRef<String>,
    pub quay: PlaceRef<String>,
    pub orders: PlaceRef<u32>,
    pub lorry: PlaceRef<String>,
}

/// A harbour with `hold` in `Hold`, so many orders and these crates in `Lorry`, and what
/// `declares` declares.
pub fn harbour(
    hold: Net,
    orders: u32,
    lorry: &[&str],
    declares: impl FnOnce(&mut NetBuilder, InHarbour),
) -> Net {
    let mut b = still();
    let hold = b.subnet_place("Hold", hold);
    let places = InHarbour {
        hold,
        hatch: b.port_of(hold, "Hatch"),
        quay: b.port_of(hold, "Quay"),
        orders: b.place("Orders"),
        lorry: b.place("Lorry"),
    };
    #[cfg(feature = "serde")]
    {
        b.serializable(places.orders);
        b.serializable(places.lorry);
    }
    b.seed(places.orders, 0..orders);
    b.seed(places.lorry, texts(lorry));
    declares(&mut b, places);
    b.build().unwrap()
}

/// `name`, which reads the whole of `Hold` along an arc with `filter` and takes an order.
/// It passes `held` if it is given, and is inline without.
pub fn sails<'b>(
    b: &'b mut NetBuilder,
    places: InHarbour,
    name: &str,
    filter: Option<Filter>,
    held: Option<&Held>,
) -> TransitionBuilder<'b> {
    let mut arc = ReadArc::new(places.hold);
    if let Some(filter) = filter {
        arc = arc.filter(filter);
    }
    let kept = held.cloned();
    let mut declared = b.transition(
        name,
        (
            arc.named("hold"),
            TakeArc::new(places.orders).named("order"),
        ),
        (),
        move |_: &Net, _: Lent<u32>| kept.iter().try_for_each(Held::pass),
    );
    match held {
        Some(held) => held.declared(&mut declared),
        None => {
            declared.inline();
        }
    }
    declared
}

/// `Load`, which passes `held` if it is given and is inline without.
pub fn load<'b>(
    b: &'b mut NetBuilder,
    places: InHarbour,
    held: Option<&Held>,
) -> TransitionBuilder<'b> {
    moves(b, "Load", (places.lorry, places.hatch), held)
}

/// `Unload`, which reads the whole of `Hold` along an arc with `filter`, takes a crate from
/// `Quay` and puts it into `Hatch`. It passes `held` if it is given, and is inline without.
pub fn unload<'b>(
    b: &'b mut NetBuilder,
    places: InHarbour,
    filter: Option<Filter>,
    held: Option<&Held>,
) -> TransitionBuilder<'b> {
    let mut arc = ReadArc::new(places.hold);
    if let Some(filter) = filter {
        arc = arc.filter(filter);
    }
    let kept = held.cloned();
    let mut declared = b.transition(
        "Unload",
        (arc.named("hold"), TakeArc::new(places.quay).named("crate")),
        (places.hatch.named("hatch"),),
        move |_: &Net, one: Lent<String>| {
            kept.iter().try_for_each(Held::pass)?;
            Ok::<_, NobodyAtHome>(((*one).clone(),))
        },
    );
    match held {
        Some(held) => held.declared(&mut declared),
        None => {
            declared.inline();
        }
    }
    declared
}

pub fn at(net: &Net, name: &str) -> PlaceId {
    net.place_named(name).unwrap()
}

/// The hold of a harbour, to read.
pub fn the_hold(net: &Net) -> &Net {
    net.subnet(at(net, "Hold")).unwrap()
}

/// Calls `f` with the hold of a harbour.
pub fn in_hold(net: &mut Net, f: &mut dyn FnMut(&mut Net)) {
    let place = at(net, "Hold");
    net.subnet_scope(place, |hold| f(hold)).unwrap();
}

/// The crates in a place of a net, oldest first, or in one of a harbour's hold.
pub fn crates(net: &Net, name: &str) -> Vec<String> {
    let net = match net.place_named(name) {
        Some(_) => net,
        None => the_hold(net),
    };
    let place = at(net, name);
    let ids: Vec<_> = net.tokens(place).map(|(id, _)| id).collect();
    let read = |id| net.token::<String>(place, id).unwrap().clone();
    ids.into_iter().map(read).collect()
}

/// Whether a firing of the transition could launch now.
pub fn firable(net: &Net, name: &str) -> bool {
    super::van::status(net, name).enabling_degree > 0
}

/// Whether the transition is enabled with degree 0.
pub fn waits(net: &Net, name: &str) -> bool {
    let status = super::van::status(net, name);
    assert_eq!(
        status.waiting_for_free_token,
        status.enabled && status.enabling_degree == 0,
        "{name}: {status:?}"
    );
    status.waiting_for_free_token
}

pub type Heard = Arc<Mutex<Vec<String>>>;

/// The name of each net, `Harbour` and `Hold`, that launches or reserves a firing from now
/// on; any other as `inside`.
pub fn listening(net: &mut Net) -> Heard {
    let names: HashMap<NetId, &str> =
        HashMap::from([(net.id(), "Harbour"), (the_hold(net).id(), "Hold")]);
    let heard = Heard::default();
    let hears = Arc::clone(&heard);
    net.observe_with(
        move |event, _, at| {
            let first = matches!(
                event,
                Event::Reserved { .. }
                    | Event::Launched {
                        tokens: Some(_),
                        ..
                    }
            );
            if first {
                let name = names.get(&at.id()).copied().unwrap_or("inside");
                hears.lock().unwrap().push(name.to_owned());
            }
        },
        Inside::Yes,
    );
    heard
}

pub fn told(heard: &Heard) -> Vec<String> {
    std::mem::take(&mut *heard.lock().unwrap())
}
