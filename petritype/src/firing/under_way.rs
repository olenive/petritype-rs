//! What a net's firings under way hold, for the runner crate: it hears of a
//! firing by its events, and may be given a net whose firings began before it
//! listened.

use std::time::Duration;

use crate::clock::SystemTime;
use crate::event::InputToken;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::limits::RoomReserved;
use crate::net::Net;
use crate::transition::{Stage, UnderWay};

use super::in_flight::tokens_of;

/// A firing of a net's own that has not ended, or the function of one that
/// has, abandoned and not found returned, as [`Net::firings_under_way`] lists it.
#[derive(Debug, Clone)]
pub struct FiringUnderWay {
    /// Its id in the net `net`.
    pub firing: FiringId,
    /// Its transition there.
    pub transition: TransitionId,
    /// The net whose firing it is: the net asked, or, for an abandoned
    /// function, a net that the one asked replaced and took it on from.
    pub net: NetId,
    /// Its transition's name in the net `net`.
    pub name: String,
    /// How far it has come.
    pub stage: FiringStage,
    /// How long ago its last try was launched, by the source of real time;
    /// `None` for one that is reserved or has ended.
    pub since_launch: Option<Duration>,
    /// When it took its tokens, or, of one that has ended, when it was
    /// launched: what the holders of a token are ordered by.
    pub since: SystemTime,
    /// When its first try was launched; `None` for one that is reserved.
    pub launched_at: Option<SystemTime>,
    /// The due instant it was chosen for, for a timed transition's.
    pub due_at: Option<SystemTime>,
    /// Its net-time deadline, where it has one.
    pub deadline_at: Option<SystemTime>,
    /// For a batch firing, its times.
    pub times: Option<u64>,
    /// Every token it took or reads; none for one that has ended.
    pub tokens: Vec<InputToken>,
    /// The room it keeps; none for one that has ended.
    pub room_reserved: Vec<RoomReserved>,
}

/// How far a firing that [`Net::firings_under_way`] lists has come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FiringStage {
    /// Reserved, waiting for its launch.
    Reserved,
    /// In flight.
    InFlight,
    /// Between tries.
    BetweenTries {
        /// Whether the function of its last try, abandoned, has not returned.
        abandoned: bool,
    },
    /// Failed, its function abandoned.
    Ended {
        /// Whether the function has returned since the net last looked, so that
        /// the net has still to tell of it.
        returned: bool,
        /// The tokens the function keeps until it returns: those that the
        /// firing read, and those it took, which were put back.
        keeps: Vec<(PlaceId, TokenId)>,
    },
}

impl Net {
    /// Every firing of this net's own that has not ended, by its id, and then
    /// each function that the engine abandoned as its firing ended, in the order
    /// they were abandoned: what the events of each that a listener missed would
    /// have told it that matters still.
    ///
    /// Hidden: for the runner crate, which takes it from a net as it is served.
    #[doc(hidden)]
    pub fn firings_under_way(&self) -> Vec<FiringUnderWay> {
        let slots = self.transitions.iter().enumerate();
        let mut firings: Vec<FiringUnderWay> = slots
            .flat_map(|(index, slot)| slot.flights.iter().map(move |flight| (index, flight)))
            .map(|(index, flight)| FiringUnderWay {
                firing: flight.id,
                transition: TransitionId::of(self.family(), index),
                net: self.id,
                name: self.transitions[index].name.clone(),
                stage: match flight.under_way() {
                    UnderWay::Reserved => FiringStage::Reserved,
                    UnderWay::InFlight => FiringStage::InFlight,
                    UnderWay::BetweenTries => FiringStage::BetweenTries {
                        abandoned: self.abandoned_of(flight.id),
                    },
                },
                since_launch: match &flight.stage {
                    Stage::BetweenTries(between) => between.began,
                    _ => flight.watch.began(),
                }
                .map(|began| flight.watch.since(began)),
                since: flight.reserved_at,
                launched_at: flight.launched_at(),
                due_at: flight.due_at,
                deadline_at: flight.watch.deadline_at(),
                times: flight.times,
                tokens: tokens_of(flight),
                room_reserved: flight.room_reserved.clone(),
            })
            .collect();
        firings.sort_unstable_by_key(|each| each.firing.0);
        let ended = self.abandoned.iter().filter(|each| {
            let mut kept = firings.iter();
            each.net != self.id || !kept.any(|firing| firing.firing == each.firing)
        });
        let ended: Vec<FiringUnderWay> = ended
            .map(|each| FiringUnderWay {
                firing: each.firing,
                transition: each.transition,
                net: each.net,
                name: each.name.clone(),
                stage: FiringStage::Ended {
                    returned: each.watch.released(),
                    keeps: each
                        .held
                        .iter()
                        .filter(|(_, token)| !crate::place::is_whole_subnet(*token))
                        .copied()
                        .collect(),
                },
                since_launch: None,
                since: each.launched_at,
                launched_at: Some(each.launched_at),
                due_at: None,
                deadline_at: None,
                times: None,
                tokens: Vec::new(),
                room_reserved: Vec::new(),
            })
            .collect();
        firings.extend(ended);
        firings
    }

    /// Whether a function abandoned in the firing `firing` of this net's own has
    /// not been found returned.
    fn abandoned_of(&self, firing: FiringId) -> bool {
        let mut own = self.abandoned.iter().filter(|each| each.net == self.id);
        own.any(|each| each.firing == firing)
    }
}
