//! The parcel distribution net: receive, sort, stage, dispatch.
//!
//! This is the conformance net `parcel-distribution` of the shared protocol
//! (`../petritype/PROTOCOL.md` §11): its places, transitions, arcs,
//! outputs, seed and deferral rule match its Python twin's,
//! `../petritype/tests/protocol_nets/parcel_distribution.py`, so that both
//! runners replay the transcripts over it. It depends on `petritype` and `serde` only, so that a runner's
//! example binary can include this file as it is.
//!
//! It is finite and deterministic, because a transcript and a test have to
//! say what they expect.
//!
//! `Receiving -Sort-> Sorting -Stage-> Staging Area -Dispatch Truck->
//! Dispatched`, seeded with seven parcels, 1 to 7, in `Receiving`. Every
//! place is serializable, a [`Parcel`] being `{"id", "deferrals"}` in JSON
//! as Python's model writes it, and `Receiving` is the net's port: the net
//! is encapsulated, as every net not declared exposed is, so from outside
//! it takes parcels only there. Four transitions, declared in this order:
//!
//! - `Sort` and `Stage` each pass one parcel on, unchanged.
//! - `Dispatch Truck` takes the whole platform at once, once it holds two
//!   parcels or more (a [`ResetArc`] with a least of 2), sends parcels away
//!   to `Dispatched` along its arc `dispatched` and back to `Staging Area`
//!   along `left`: every fourth parcel misses its first truck
//!   ([`dispatch_truck`]).
//! - `Dispatch Last Truck`, the same transition function and outputs with a
//!   least of 1, takes what is left once nothing more is coming:
//!   [`InhibitorArc`]s on `Receiving` and `Sorting` hold it back while
//!   either holds a parcel.
//!
//! Run to the end under the default tie-break, the first declared, it fires
//! sixteen times: `Sort` seven times, `Stage` seven times, `Dispatch Truck`
//! once, carrying 1, 2, 3, 5, 6 and 7 and leaving parcel 4 behind alone, and
//! `Dispatch Last Truck` once, carrying parcel 4.

use petritype::{
    BuildError, InhibitorArc, Lent, Net, NetBuilder, PassOn, PlaceRef, ResetArc, TakeArc,
    TransitionId,
};
use serde::{Deserialize, Serialize};

/// A parcel, and how many trucks have already gone without it. The field
/// names are the Python model's, so the JSON forms agree; `deferrals`
/// defaults to 0 there, and so here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Parcel {
    pub id: u32,
    #[serde(default)]
    pub deferrals: u32,
}

/// The net, its places, and the two transitions that dispatch.
pub struct ParcelDistribution {
    pub net: Net,
    /// Where parcels arrive, the port.
    pub receiving: PlaceRef<Parcel>,
    /// Parcels sorted, waiting to be staged.
    pub sorting: PlaceRef<Parcel>,
    /// The platform: parcels staged, and those a truck left behind.
    pub staging: PlaceRef<Parcel>,
    /// Every parcel gone on a truck, in the order they went.
    pub dispatched: PlaceRef<Parcel>,
    /// `Dispatch Truck`: the whole platform, once it holds two parcels.
    pub dispatch_truck: TransitionId,
    /// `Dispatch Last Truck`: what is left, once nothing more is coming.
    pub dispatch_last_truck: TransitionId,
}

/// Both trucks' transition function: what it returns first, for the arc
/// `dispatched`, leaves on the truck, passed on as it is; what it returns
/// second, for `left`, waits for the next one. Every fourth parcel misses
/// its first truck, and is counted as deferred: a changed parcel, so a new
/// token, built from a copy.
pub fn dispatch_truck(parcels: Vec<Lent<'_, Parcel>>) -> (Vec<PassOn<Parcel>>, Vec<Parcel>) {
    let (mut gone, mut left) = (Vec::new(), Vec::new());
    for parcel in parcels {
        if parcel.id % 4 == 0 && parcel.deferrals == 0 {
            let mut deferred = (*parcel).clone();
            deferred.deferrals += 1;
            left.push(deferred);
        } else {
            gone.push(parcel.pass_on());
        }
    }
    (gone, left)
}

/// The parcel distribution net: parcels 1 to 7 in
/// `Receiving`, none yet deferred, every other place empty, every
/// transition switched on, no parameters, `Receiving` its port.
pub fn build_parcel_distribution() -> Result<ParcelDistribution, BuildError> {
    let mut b = NetBuilder::new();
    // So that a viewer in process can put the net back to its seed.
    b.resettable();
    let receiving = b.place::<Parcel>("Receiving");
    let sorting = b.place::<Parcel>("Sorting");
    let staging = b.place::<Parcel>("Staging Area");
    let dispatched = b.place::<Parcel>("Dispatched");
    // Every place's parcels go over the wire as JSON, and parcels come in
    // from outside at `Receiving`.
    for place in [receiving, sorting, staging, dispatched] {
        b.serializable(place);
    }
    b.port(receiving);
    b.seed(receiving, (1..=7).map(|id| Parcel { id, deferrals: 0 }));

    b.transition(
        "Sort",
        (TakeArc::new(receiving).named("parcel"),),
        (sorting.named("parcel").passing_on("parcel"),),
        |parcel: Lent<Parcel>| (parcel.pass_on(),),
    );
    b.transition(
        "Stage",
        (TakeArc::new(sorting).named("parcel"),),
        (staging.named("parcel").passing_on("parcel"),),
        |parcel: Lent<Parcel>| (parcel.pass_on(),),
    );
    let dispatch_truck_id = b
        .transition(
            "Dispatch Truck",
            (ResetArc::new(staging).at_least(2).named("parcels"),),
            (
                dispatched
                    .named("dispatched")
                    .passing_on("parcels")
                    .at_least(0),
                staging.named("left").at_most_as_many_as("parcels"),
            ),
            dispatch_truck,
        )
        .id();
    let dispatch_last_truck = b
        .transition(
            "Dispatch Last Truck",
            (ResetArc::new(staging).at_least(1).named("parcels"),),
            (
                dispatched
                    .named("dispatched")
                    .passing_on("parcels")
                    .at_least(0),
                staging.named("left").at_most_as_many_as("parcels"),
            ),
            dispatch_truck,
        )
        .inhibitor(InhibitorArc::new(receiving).named("receiving"))
        .inhibitor(InhibitorArc::new(sorting).named("sorting"))
        .id();

    Ok(ParcelDistribution {
        net: b.build()?,
        receiving,
        sorting,
        staging,
        dispatched,
        dispatch_truck: dispatch_truck_id,
        dispatch_last_truck,
    })
}
