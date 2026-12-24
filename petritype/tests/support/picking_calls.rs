//! The net whose functions record what a net asks of a binding function
//! that picks the tokens of an arc of a number, shared by the library's
//! record and the runner's
//! (`what_a_net_asks_of_a_binding_function_that_picks.rs`,
//! `petritype-runner/tests/a_request_asks_a_binding_function_that_picks_these_questions.rs`):
//! worked example 2 of the rules.
//!
//! `Shelf` holds p1 to p10, weighing 3 9 4 9 1 7 2 8 5 6 kg; `Pallets`
//! holds `small` (up to 15 kg), then `large` (up to 20). `Load` takes two
//! parcels, which its binding function `heaviest_two` picks, and a pallet,
//! which the engine picks; its guard `fits` asks that the parcels are
//! within the pallet's limit. `Weigh`, which waits for its launch, reads
//! one parcel. Each of `heaviest_two`, `fits` and `load`, Load's transition
//! function, is recorded with what it is handed: a parcel by its name, a
//! pallet by its name.

#![allow(dead_code, reason = "each test binary uses the parts it needs")]

use std::sync::{Arc, Mutex, PoisonError};

use petritype::{
    BindingFunction, Candidates, Filter, Guard, Lent, Net, NetBuilder, ReadArc, TakeArc,
    TransitionId,
};

/// The calls of a net's functions, each as `name(arguments)`, in order.
#[derive(Clone, Default)]
pub struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    pub fn record(&self, call: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    pub fn calls(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn clear(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[derive(Debug, Clone)]
pub struct Parcel {
    pub name: String,
    pub weight: u32,
}

#[derive(Debug, Clone)]
pub struct Pallet {
    pub name: String,
    pub limit: u32,
}

const WEIGHTS: [u32; 10] = [3, 9, 4, 9, 1, 7, 2, 8, 5, 6];

/// Parcels as a call writes them: `[p2, p4]`.
fn listed<'a>(parcels: impl IntoIterator<Item = &'a Parcel>) -> String {
    let names: Vec<&str> = parcels
        .into_iter()
        .map(|parcel| parcel.name.as_str())
        .collect();
    format!("[{}]", names.join(", "))
}

/// A closure as `heaviest_two`.
fn picking<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, Parcel>) -> Option<(Vec<&'a Parcel>,)>,
{
    f
}

/// The whole shelf, `Load` going back from `small` to `large`.
pub const GOES_BACK: &str = "goes_back";
/// `Weigh` reserved, reading p4.
pub const READ: &str = "read";
/// `heaviest_two` answering three parcels.
pub const FAILS: &str = "fails";
/// One parcel on the shelf.
pub const SHORT: &str = "short";
/// Two parcels on the shelf, `Weigh` reserved, reading p2.
pub const WAITING: &str = "waiting";

/// The net of `situation`, with `Load`'s id and `Weigh`'s.
pub fn net_of(situation: &'static str, asked: &Asked) -> (Net, TransitionId, TransitionId) {
    let count = match situation {
        SHORT => 1,
        WAITING => 2,
        _ => 10,
    };
    let read = if situation == WAITING { "p2" } else { "p4" };
    let mut b = NetBuilder::new();
    let shelf = b.place::<Parcel>("Shelf");
    let pallets = b.place::<Pallet>("Pallets");
    let vans = b.place::<String>("Vans");
    let weighed = b.place::<String>("Weighed");
    b.seed(
        shelf,
        WEIGHTS[..count]
            .iter()
            .enumerate()
            .map(|(at, &weight)| Parcel {
                name: format!("p{}", at + 1),
                weight,
            }),
    );
    b.seed(
        pallets,
        [("small", 15), ("large", 20)].map(|(name, limit)| Pallet {
            name: name.to_owned(),
            limit,
        }),
    );
    let (bind, fits, load) = (asked.clone(), asked.clone(), asked.clone());
    let load = b
        .transition(
            "Load",
            (
                TakeArc::new(shelf).list_of(2).named("parcels"),
                TakeArc::new(pallets).named("pallet"),
            ),
            (vans.named("van"),),
            move |parcels: Vec<Lent<Parcel>>, pallet: Lent<Pallet>| {
                load.record(format!(
                    "load({}, {})",
                    listed(parcels.iter().map(|parcel| &**parcel)),
                    pallet.name
                ));
                (pallet.name.clone(),)
            },
        )
        .inline()
        .guard(Guard::function(
            "fits",
            ("parcels", "pallet"),
            move |parcels: &[&Parcel], pallet: &Pallet| {
                fits.record(format!(
                    "fits({}, {})",
                    listed(parcels.iter().copied()),
                    pallet.name
                ));
                parcels.iter().map(|parcel| parcel.weight).sum::<u32>() <= pallet.limit
            },
        ))
        .binding_function(BindingFunction::function(
            "heaviest_two",
            ("parcels",),
            ("parcels",),
            picking(move |parcels: Candidates<'_, Parcel>| {
                bind.record(format!("heaviest_two({})", listed(parcels)));
                // Stable: the older first among equals.
                let mut heaviest = parcels.to_vec();
                heaviest.sort_by_key(|parcel| std::cmp::Reverse(parcel.weight));
                heaviest.truncate(if situation == FAILS { 3 } else { 2 });
                Some((heaviest,))
            }),
        ))
        .id();
    let weigh = b
        .transition(
            "Weigh",
            (ReadArc::new(shelf)
                .filter(Filter::function("read", move |parcel: &Parcel| {
                    parcel.name == read
                }))
                .named("parcel"),),
            (weighed.named("weighed"),),
            |parcel: &Parcel| (parcel.name.clone(),),
        )
        .inline()
        .waits_for_launch()
        .id();
    let mut net = b.build().expect("the net builds");
    // The check calls the functions too.
    net.check_kept_answers(false);
    (net, load, weigh)
}
