//! The transit net: a city whose vehicles carry nets of their own, and
//! which runs its journey on its own.
//!
//! This is the conformance net `transit` of the shared protocol
//! (`../petritype/PROTOCOL.md` §11): its places, transitions, guards,
//! parameters, seed and JSON match its Python twin's,
//! `../petritype/examples/tokens_as_nets/transit.py`, so that both runners
//! replay the transcript over it. It depends on `petritype`, `serde` and `serde_json` only, so that a
//! runner's example binary can include this file as it is.
//!
//! **A vehicle's state is where its doors are.** Every template has two
//! control places, `Doors Open` and `Doors Closed`, holding one token per
//! door, the door's name: `Front` on a bus, a tram or a shuttle, `Bow` and
//! `Stern` on a ferry, every door open as built. With the announcement they
//! make the vehicle's phase: a door open and no announcement standing is
//! boarding, a door open and an announcement standing is alighting, every
//! door closed is under way. A cabin's own transitions say so with arcs (a
//! read arc on `Doors Open` and an inhibitor arc on `Announcements` for
//! boarding, a read arc on `Announcements` for alighting); the city's
//! guards ask for the vehicle of the arc that takes it and read
//! its cabin; and transitions on both sides move the doors from one place to
//! the other: `Board` wants
//! a door open and no announcement; the cabin closes its doors one at a
//! time once the city has signalled and everyone aboard has settled
//! (`Close Doors`); `Depart` takes
//! only a vehicle with no door open; `Arrive` opens every door and puts the
//! announcement up in its own transition function; `Alight` wants the
//! announcement; and the cabin takes it down once everyone has gone (`Clear
//! Announcement`), which leaves it boarding. So the journey runs under
//! unnamed [`Net::fire`]s, with nothing switched off and no transition
//! picked by name.
//!
//! **The city says when to close the doors.** The city and its cabins launch in
//! turn, so a cabin left to itself would close its doors before everyone had
//! boarded. `Close Doors` therefore takes a token from the cabin's port
//! `Departure Signal`, one for each door, and only the city's `Signal
//! <station>` puts them there. Those transitions have the lowest priority in
//! the city, so that they fire only once it has nothing else to fire: nobody
//! else can board, alight, depart or arrive.
//!
//! Vehicles go round a fixed loop, `Depot`, `Central`, `Harbour`, `Airport`
//! and back ([`Location::next`]), unless the net parameter `destination`
//! names a station; passengers who step off go to `Arrived`, never back to
//! a platform, or they would board again where they got off. An empty
//! vehicle closes up and moves on, so once everyone has arrived the
//! vehicles go on circulating.
//!
//! **The city reaches a cabin only at its ports.** Every net is encapsulated
//! unless its definition declares it exposed, so from outside it takes tokens
//! only at the places it marks as ports. A cabin's ports are `Door`, where
//! `Board` puts a passenger in and `Alight` takes one out, and
//! `Announcements`, `Doors Open` and `Doors Closed`, where `Arrive` opens
//! the doors and puts the announcement up, and `Departure Signal`, where
//! `Signal <station>` tells the cabin to close them. Each arc of the city that hands
//! a transition function a vehicle names the ports that function reaches,
//! so a drawing of the city shows every way it reaches into a cabin. The
//! city is encapsulated too: its one port is `Depot`, where a vehicle comes
//! into service from outside.
//!
//! As two places, the doors show the phase on a drawing of the cabin, and a
//! vehicle with more doors has more tokens.

use std::error::Error;
use std::fmt;

use petritype::{
    CarryOn, Guard, InhibitorArc, Lent, NamedArc, Nested, Net, NetBuilder, NetError, OutputArc,
    Param, Params, PassOn, PlaceRef, Placement, PlacementFunction, Reach, ReadArc, SurveyArc,
    TakeArc, TemplateError, Templates, TieBreak, TokenId, TransitionId,
};
use serde::{Deserialize, Serialize};

/// An error of any kind that can cross a thread: what a template's factory
/// and [`build_city`] return.
pub type BoxedError = Box<dyn Error + Send + Sync>;

/// The four stations. A destination is written as the station's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Location {
    Depot,
    Central,
    Harbour,
    Airport,
}

impl Location {
    pub const ALL: [Location; 4] = [
        Location::Depot,
        Location::Central,
        Location::Harbour,
        Location::Airport,
    ];

    /// The next station on the loop every vehicle follows: `Depot`,
    /// `Central`, `Harbour`, `Airport`, and back to `Depot`.
    pub fn next(self) -> Location {
        match self {
            Location::Depot => Location::Central,
            Location::Central => Location::Harbour,
            Location::Harbour => Location::Airport,
            Location::Airport => Location::Depot,
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// What a vehicle is, which decides the template its cabin is built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Bus,
    Tram,
    Ferry,
    Shuttle,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Bus, Kind::Tram, Kind::Ferry, Kind::Shuttle];

    /// The name of the template its cabin is built from.
    pub fn template(self) -> &'static str {
        match self {
            Kind::Bus | Kind::Tram => "Cabin",
            Kind::Ferry => "Deck",
            Kind::Shuttle => "Pod",
        }
    }

    /// Its cabin's doors, by name, in the order its template builds them.
    pub fn doors(self) -> &'static [&'static str] {
        match self {
            Kind::Bus | Kind::Tram | Kind::Shuttle => FRONT_DOOR,
            Kind::Ferry => BOW_AND_STERN,
        }
    }
}

/// A vehicle token: what the city knows about it, and the net inside it.
///
/// Its JSON form is `{"name", "kind", "destination", "cabin"}`, the cabin
/// in the saved form of a [`Net`] (PROTOCOL.md §12.5), which is how a saved
/// city carries what is inside its vehicles.
#[derive(Serialize, Deserialize)]
pub struct Vehicle {
    pub name: String,
    pub kind: Kind,
    /// Where it is going: set by `Depart`, cleared by `Arrive`, `None`
    /// whenever it stands at a station.
    pub destination: Option<Location>,
    /// The one inner net, called `cabin` whatever the template.
    pub cabin: Net,
}

/// The inner net is left out of the label: a diagram of the city shows the
/// vehicle, and [`Net::nested`] is how to look inside.
impl fmt::Debug for Vehicle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vehicle")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("destination", &self.destination)
            .finish_non_exhaustive()
    }
}

/// One inner net, `cabin`, and a duplicate that rebuilds it from its template:
/// what lets the city be snapshotted.
impl Nested for Vehicle {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cabin", &self.cabin)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cabin", &mut self.cabin)]
    }

    fn duplicate(&self) -> Result<Self, NetError> {
        Ok(Vehicle {
            name: self.name.clone(),
            kind: self.kind,
            destination: self.destination,
            cabin: self.cabin.duplicate()?,
        })
    }
}

impl Vehicle {
    /// A vehicle standing still with nobody aboard and every door open, so
    /// boarding, its cabin built from its kind's template with the
    /// template's defaults.
    pub fn new(name: &str, kind: Kind, templates: &Templates) -> Result<Vehicle, TemplateError> {
        Vehicle::with_params(name, kind, templates, &Params::new())
    }

    /// [`Vehicle::new`], its cabin built with `params`.
    pub fn with_params(
        name: &str,
        kind: Kind,
        templates: &Templates,
        params: &Params,
    ) -> Result<Vehicle, TemplateError> {
        Ok(Vehicle {
            name: name.to_owned(),
            kind,
            destination: None,
            cabin: templates.build(kind.template(), params)?,
        })
    }

    /// The vehicle round a stand-in cabin ([`Net::stand_in`]): what a
    /// transition function that changes its data builds the new vehicle
    /// from, to carry the cabin on ([`Lent::carry_on`]).
    pub fn with_stand_in(&self) -> Vehicle {
        Vehicle {
            name: self.name.clone(),
            kind: self.kind,
            destination: self.destination,
            cabin: Net::stand_in(),
        }
    }

    /// A place of the cabin by name, typed: a transition function that
    /// reaches inside knows the templates' place names, not their handles.
    pub fn place(&self, name: &'static str) -> Result<PlaceRef<String>, TransitError> {
        self.cabin
            .place_ref::<String>(name)
            .ok_or_else(|| TransitError::NoPlace {
                vehicle: self.name.clone(),
                place: name,
            })
    }
}

// ----- the inner nets -------------------------------------------------------

/// The doors of a `Cabin` and of a `Pod`: one, at the front.
pub const FRONT_DOOR: &[&str] = &["Front"];
/// The doors of a `Deck`: the bow's, then the stern's.
pub const BOW_AND_STERN: &[&str] = &["Bow", "Stern"];

/// Inner parameter `seats`: how many seats there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeatCount(pub i64);

/// Inner parameter `capacity`: how many passengers fit aboard, door
/// included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capacity(pub i64);

/// The three templates, `Cabin`, `Deck` and `Pod`: what builds a cabin
/// again from a saved vehicle.
pub fn templates() -> Templates {
    let mut templates = Templates::new();
    templates
        .register("Cabin", cabin)
        .register("Deck", deck)
        .register("Pod", pod);
    templates
}

/// The template parameter `tie_break`, `"first_declared"` (the default),
/// `"last_declared"` or `"round_robin"`: how the cabin breaks ties, fixed
/// when it is built.
fn tie_break(params: &Params) -> Result<TieBreak, String> {
    let Some(value) = params.get("tie_break") else {
        return Ok(TieBreak::FirstDeclared);
    };
    match value.as_str() {
        Some("first_declared") => Ok(TieBreak::FirstDeclared),
        Some("last_declared") => Ok(TieBreak::LastDeclared),
        Some("round_robin") => Ok(TieBreak::RoundRobin),
        _ => Err(format!(
            "template parameter \"tie_break\" must be first_declared, last_declared or \
             round_robin, not {value}"
        )),
    }
}

/// The name [`tie_break`] reads for `tie_break`.
fn tie_break_name(tie_break: TieBreak) -> &'static str {
    match tie_break {
        TieBreak::LastDeclared => "last_declared",
        TieBreak::RoundRobin => "round_robin",
        _ => "first_declared",
    }
}

/// A whole number from a template's parameters, or its default when the
/// parameter is not given.
fn number(params: &Params, name: &str, default: i64) -> Result<i64, String> {
    match params.get(name) {
        None => Ok(default),
        Some(value) => value.as_i64().ok_or_else(|| {
            format!("template parameter {name:?} must be a whole number, not {value}")
        }),
    }
}

/// A place of passengers (or of announcements, or of doors), saved with
/// the vehicle.
fn place(b: &mut NetBuilder, name: &str) -> PlaceRef<String> {
    let place = b.place::<String>(name);
    b.serializable(place);
    place
}

/// A [`place`] the city reaches: one of the cabin's ports.
fn port(b: &mut NetBuilder, name: &str) -> PlaceRef<String> {
    let place = place(b, name);
    b.port(place);
    place
}

/// An inhibitor arc that holds its transition back while `place`, named
/// `name`, holds anyone, named after the place in lower case with
/// underscores; on `Seats` it is `seated`, since `seats` names a parameter.
fn empty(place: PlaceRef<String>, name: &str) -> NamedArc<InhibitorArc<String>> {
    let arc = if name == "Seats" {
        String::from("seated")
    } else {
        name.to_lowercase().replace(' ', "_")
    };
    InhibitorArc::new(place).named(arc)
}

/// The places a template's phase is read from: `Announcements`, and the
/// doors, `Doors Open` and `Doors Closed`, one token per door, the door's
/// name. A door open and no announcement standing is boarding; a door open
/// and an announcement standing is alighting; every door closed is under
/// way. And `Departure Signal`, one token for each door to close. All four are
/// ports, since `Arrive`, a transition function of the city, opens the doors
/// and puts the announcement up, and that of `Signal <station>` gives the
/// signal.
#[derive(Clone, Copy)]
struct Control {
    announcements: PlaceRef<String>,
    open: PlaceRef<String>,
    closed: PlaceRef<String>,
    signal: PlaceRef<String>,
}

impl Control {
    /// The four places, in that order, after the template's passenger
    /// places, built with every one of `doors` open: a vehicle starts at a
    /// station, boarding.
    fn declare(b: &mut NetBuilder, doors: &[&str]) -> Control {
        let announcements = port(b, "Announcements");
        let open = port(b, "Doors Open");
        let closed = port(b, "Doors Closed");
        let signal = port(b, "Departure Signal");
        b.seed(open, doors.iter().map(|door| door.to_string()));
        Control {
            announcements,
            open,
            closed,
            signal,
        }
    }
}

/// The parameters of a template, each saved under its wire name: `seats`
/// where the template has seats, and `capacity`.
fn parameters(b: &mut NetBuilder, seats: Option<i64>, capacity: i64) {
    if let Some(seats) = seats {
        b.param("seats", SeatCount(seats));
    }
    b.param("capacity", Capacity(capacity));
}

/// `Sit`'s guard: fewer are seated than the cabin has seats.
fn seat_free(seated: &[&String], seats: &SeatCount) -> bool {
    (seated.len() as i64) < seats.0
}

/// `Stand`'s guard: every seat is taken.
fn seats_full(seated: &[&String], seats: &SeatCount) -> bool {
    seated.len() as i64 >= seats.0
}

/// `Sit` or `Stand`, at the cabin's `Door`: a passenger from the door,
/// everyone seated for the guard to count, a door open (a read arc) and no
/// announcement standing (an inhibitor arc), towards `to` as `output`.
fn find_a_place(
    b: &mut NetBuilder,
    name: &str,
    door: PlaceRef<String>,
    seated: PlaceRef<String>,
    control: Control,
    to: OutputArc<String>,
    guard: Guard,
) {
    b.transition(
        name,
        (
            TakeArc::new(door).named("passenger"),
            SurveyArc::new(seated).named("seated"),
            ReadArc::new(control.open).named("doors_open"),
        ),
        (to.passing_on("passenger"),),
        |who: Lent<String>, _seated: Vec<&String>, _doors_open: &String| (who.pass_on(),),
    )
    .inhibitor(empty(control.announcements, "Announcements"))
    .guard(guard);
}

/// A passenger from `from` makes for the door while an announcement stands
/// (a read arc).
fn make_for_the_door(
    b: &mut NetBuilder,
    name: &str,
    from: PlaceRef<String>,
    door: PlaceRef<String>,
    control: Control,
) {
    b.transition(
        name,
        (
            TakeArc::new(from).named("passenger"),
            ReadArc::new(control.announcements).named("announcements"),
        ),
        (door.named("door").passing_on("passenger"),),
        |who: Lent<String>, _announcement: &String| (who.pass_on(),),
    );
}

/// `Close Doors` and `Clear Announcement`, declared last in every template.
/// `Close Doors` moves one door from `Doors Open` to `Doors Closed`, its
/// name passing through, for each token of `Departure Signal`, while nobody
/// is at the `Door` and no
/// announcement stands (two inhibitor arcs), so it fires once per open
/// door; an empty vehicle closes too, and moves on. `Clear Announcement`
/// takes the announcement down while nobody is in any of `aboard`, each
/// place with its name (an inhibitor arc each), which leaves the vehicle
/// boarding, its doors still open.
fn door_transitions(
    b: &mut NetBuilder,
    door: PlaceRef<String>,
    control: Control,
    aboard: Vec<(PlaceRef<String>, &str)>,
) {
    b.transition(
        "Close Doors",
        (
            TakeArc::new(control.open).named("open_door"),
            TakeArc::new(control.signal).named("signal"),
        ),
        (control.closed.named("doors_closed").passing_on("open_door"),),
        |open_door: Lent<String>, _signal: Lent<String>| (open_door.pass_on(),),
    )
    .inhibitor(empty(door, "Door"))
    .inhibitor(empty(control.announcements, "Announcements"));
    let mut clear = b.transition(
        "Clear Announcement",
        (TakeArc::new(control.announcements).named("announcement"),),
        (),
        |_announcement: Lent<String>| {},
    );
    for (place, name) in aboard {
        clear.inhibitor(empty(place, name));
    }
}

/// `Cabin`, for a bus or a tram: `Door`, `Seats`, `Standing`,
/// `Announcements`, `Doors Open`, `Doors Closed`, `Departure Signal`, one
/// door, `Front`; parameters `seats` (2) and `capacity` (6). `Door` and the
/// last four are its ports.
///
/// Passengers who come in at the `Door` sit while there are seats and stand
/// once there are none, while the vehicle is boarding; while an
/// announcement stands, everyone goes back to the `Door`. "Go To Door" is two
/// transitions, one from `Seats` and one from `Standing`: a transition needs
/// a token in every input place, so one transition cannot take from
/// whichever of two places has someone in it.
pub fn cabin(params: &Params) -> Result<Net, BoxedError> {
    let seats = number(params, "seats", 2)?;
    let capacity = number(params, "capacity", 6)?;
    let mut b = NetBuilder::new();
    b.tie_break(tie_break(params)?);
    let door = port(&mut b, "Door");
    let seated = place(&mut b, "Seats");
    let standing = place(&mut b, "Standing");
    let control = Control::declare(&mut b, FRONT_DOOR);
    parameters(&mut b, Some(seats), capacity);

    let seat_free = Guard::function("seat_free", ("seated", "seats"), seat_free);
    let seats_full = Guard::function("seats_full", ("seated", "seats"), seats_full);
    let seats = seated.named("seats");
    find_a_place(&mut b, "Sit", door, seated, control, seats, seat_free);
    let standing_out = standing.named("standing");
    find_a_place(
        &mut b,
        "Stand",
        door,
        seated,
        control,
        standing_out,
        seats_full,
    );
    make_for_the_door(&mut b, "Go To Door", seated, door, control);
    make_for_the_door(&mut b, "Go To Door From Standing", standing, door, control);
    let aboard = vec![(door, "Door"), (seated, "Seats"), (standing, "Standing")];
    door_transitions(&mut b, door, control, aboard);
    Ok(b.build()?)
}

/// `Deck`, for a ferry: `Door`, `Lower Deck`, `Upper Deck`,
/// `Announcements`, `Doors Open`, `Doors Closed`, `Departure Signal`, two
/// doors, `Bow` and `Stern`; parameter `capacity` (40). `Door` and the last
/// four are its ports. Passengers go below while the ferry is boarding, may go up
/// whenever, and come back to the door from either deck while an
/// announcement stands.
pub fn deck(params: &Params) -> Result<Net, BoxedError> {
    let capacity = number(params, "capacity", 40)?;
    let mut b = NetBuilder::new();
    b.tie_break(tie_break(params)?);
    let door = port(&mut b, "Door");
    let lower = place(&mut b, "Lower Deck");
    let upper = place(&mut b, "Upper Deck");
    let control = Control::declare(&mut b, BOW_AND_STERN);
    parameters(&mut b, None, capacity);

    b.transition(
        "Go Below",
        (
            TakeArc::new(door).named("passenger"),
            ReadArc::new(control.open).named("doors_open"),
        ),
        (lower.named("lower_deck").passing_on("passenger"),),
        |who: Lent<String>, _doors_open: &String| (who.pass_on(),),
    )
    .inhibitor(empty(control.announcements, "Announcements"));
    b.transition(
        "Go Up",
        (TakeArc::new(lower).named("passenger"),),
        (upper.named("upper_deck").passing_on("passenger"),),
        |who: Lent<String>| (who.pass_on(),),
    );
    make_for_the_door(&mut b, "Go To Door", lower, door, control);
    make_for_the_door(&mut b, "Go To Door From Upper Deck", upper, door, control);
    let aboard = vec![(door, "Door"), (lower, "Lower Deck"), (upper, "Upper Deck")];
    door_transitions(&mut b, door, control, aboard);
    Ok(b.build()?)
}

/// `Pod`, for a shuttle: `Door`, `Seats`, `Announcements`, `Doors Open`,
/// `Doors Closed` and `Departure Signal`, one door, `Front`, and nobody
/// standing; parameters `seats` (4) and `capacity` (as many as the seats).
/// `Door` and the last four are its ports.
pub fn pod(params: &Params) -> Result<Net, BoxedError> {
    let seats = number(params, "seats", 4)?;
    // Built from the seats alone, as the Python twin builds it: a pod
    // whose capacity was set since says so in what it was built with.
    let capacity = seats;
    let mut b = NetBuilder::new();
    b.tie_break(tie_break(params)?);
    let door = port(&mut b, "Door");
    let seated = place(&mut b, "Seats");
    let control = Control::declare(&mut b, FRONT_DOOR);
    parameters(&mut b, Some(seats), capacity);

    let seat_free = Guard::function("seat_free", ("seated", "seats"), seat_free);
    let seats = seated.named("seats");
    find_a_place(&mut b, "Sit", door, seated, control, seats, seat_free);
    make_for_the_door(&mut b, "Go To Door", seated, door, control);
    door_transitions(
        &mut b,
        door,
        control,
        vec![(door, "Door"), (seated, "Seats")],
    );
    Ok(b.build()?)
}

/// The places of every template that hold no passengers: the
/// announcements, the doors and the signal to close them.
pub const CONTROL_PLACES: [&str; 4] = [
    "Announcements",
    "Doors Open",
    "Doors Closed",
    "Departure Signal",
];

/// How many passengers are aboard: every token in every place but
/// [`CONTROL_PLACES`], whatever the template.
pub fn aboard(cabin: &Net) -> i64 {
    let tokens: usize = cabin
        .places()
        .filter(|(_, info)| !CONTROL_PLACES.contains(&info.name))
        .map(|(_, info)| info.count)
        .sum();
    tokens as i64
}

/// Whether a place of a cabin, named as the city's guards name it, holds a
/// token; `None` for a template without it.
pub fn occupied(cabin: &Net, place: &str) -> Option<bool> {
    cabin.place_named(place).map(|place| cabin.count(place) > 0)
}

// ----- the city -------------------------------------------------------------

/// Net parameter `destination`: an override of the loop. `None` (`null` on
/// the wire), as built, sends every vehicle on to the next station
/// ([`Location::next`]); a station sends every departure there until it is
/// set back to `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination(pub Option<Location>);

/// Who waits where when the city is built, oldest first: seven passengers
/// on three platforms.
pub const WAITING: [(Location, &[&str]); 3] = [
    (Location::Depot, &["Ada", "Bram", "Cato"]),
    (Location::Central, &["Dara", "Eve"]),
    (Location::Harbour, &["Finn", "Gwen"]),
];

/// What a transition function that reaches inside a vehicle can find wrong.
#[derive(Debug)]
pub enum TransitError {
    /// The vehicle's cabin has no such place: a template without it.
    NoPlace {
        vehicle: String,
        place: &'static str,
    },
    /// A vehicle in transit with nowhere to go.
    NoDestination { vehicle: String },
    /// A vehicle asked to let a passenger alight with nobody at its door.
    NobodyAtTheDoor { vehicle: String },
    /// The cabin refused a call.
    Net(NetError),
}

impl fmt::Display for TransitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransitError::NoPlace { vehicle, place } => {
                write!(f, "{vehicle} has no place {place:?} inside")
            }
            TransitError::NoDestination { vehicle } => {
                write!(f, "{vehicle} is in transit with no destination")
            }
            TransitError::NobodyAtTheDoor { vehicle } => {
                write!(f, "nobody is at the door of {vehicle}")
            }
            TransitError::Net(error) => write!(f, "{error}"),
        }
    }
}

impl Error for TransitError {}

impl From<NetError> for TransitError {
    fn from(error: NetError) -> Self {
        TransitError::Net(error)
    }
}

/// One place per station, of one kind of token.
#[derive(Debug)]
pub struct ByLocation<T> {
    pub places: [PlaceRef<T>; 4],
}

/// Written out: a derive would ask `T: Copy`, and a handle is `Copy` whatever
/// its token is.
impl<T> Clone for ByLocation<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for ByLocation<T> {}

impl<T> ByLocation<T> {
    pub fn at(&self, location: Location) -> PlaceRef<T> {
        self.places[location as usize]
    }
}

/// The city: its net, its places and its transitions.
pub struct City {
    pub net: Net,
    pub stations: ByLocation<Vehicle>,
    pub platforms: ByLocation<String>,
    pub in_transit: PlaceRef<Vehicle>,
    pub arrived: PlaceRef<String>,
    pub board: [TransitionId; 4],
    pub alight: [TransitionId; 4],
    pub depart: [TransitionId; 4],
    pub arrive: TransitionId,
}

/// The cabin of the front vehicle at a station or in transit, read through
/// [`Net::nested`].
pub fn front_cabin(net: &Net, place: PlaceRef<Vehicle>) -> Option<&Net> {
    let (token, _) = net.tokens(place.id()).next()?;
    let mut nets = net.nested(place.id(), token)?;
    (!nets.is_empty()).then(|| nets.remove(0).1)
}

// The city's guards: each asks for the vehicle its arc would hand the
// transition function, and reads its cabin.

/// Whether a cabin is boarding: a door is open, and no announcement stands.
fn boarding(cabin: &Net) -> bool {
    occupied(cabin, "Doors Open") == Some(true) && occupied(cabin, "Announcements") == Some(false)
}

/// `Board`'s guard: the vehicle is boarding and has room (everyone in the
/// cabin, door included, below capacity).
fn can_board(vehicle: &Vehicle) -> bool {
    let cabin = &vehicle.cabin;
    boarding(cabin)
        && aboard(cabin)
            < cabin
                .param::<Capacity>("capacity")
                .map_or(0, |capacity| capacity.0)
}

/// `Alight`'s guard: the vehicle is alighting (an announcement standing)
/// and someone is at its door.
fn can_alight(vehicle: &Vehicle) -> bool {
    occupied(&vehicle.cabin, "Announcements") == Some(true)
        && occupied(&vehicle.cabin, "Door") == Some(true)
}

/// `Depart`'s guard: every door of the vehicle is closed, so everyone who
/// boarded has settled.
fn can_depart(vehicle: &Vehicle) -> bool {
    occupied(&vehicle.cabin, "Doors Open") == Some(false)
}

/// `Signal`'s guard: the vehicle is boarding and has had no signal to close
/// its doors.
fn can_be_signalled(vehicle: &Vehicle) -> bool {
    boarding(&vehicle.cabin) && occupied(&vehicle.cabin, "Departure Signal") == Some(false)
}

/// The city: one bus at `Depot` and one ferry at
/// `Harbour`, each with nobody aboard and every door open, the
/// passengers of [`WAITING`] on their platforms, `destination` unset and
/// every transition switched on. `Depot` is its one port, where a vehicle
/// comes into service from outside.
pub fn build_city() -> Result<City, BoxedError> {
    build_city_with(None)
}

/// [`build_city`] with the net parameter `destination` set as built: the
/// runner's `transit` entry takes it as a load parameter, as the Python
/// factory takes it as a keyword.
pub fn build_city_with(destination: Option<Location>) -> Result<City, BoxedError> {
    build_city_tied(destination, TieBreak::FirstDeclared)
}

/// [`build_city_with`], the city and the cabins of its vehicles breaking
/// ties by `tie_break`, fixed as they are built (the template parameter
/// `tie_break` of each cabin).
pub fn build_city_tied(
    destination: Option<Location>,
    tie_break: TieBreak,
) -> Result<City, BoxedError> {
    let templates = templates();
    let mut cabins = Params::new();
    if tie_break != TieBreak::FirstDeclared {
        cabins.insert("tie_break".into(), tie_break_name(tie_break).into());
    }
    let mut b = NetBuilder::new();
    b.templates(&templates);
    b.tie_break(tie_break);
    let stations = ByLocation {
        places: Location::ALL.map(|location| b.place_nested::<Vehicle>(location.to_string())),
    };
    let platforms = ByLocation {
        places: Location::ALL.map(|location| b.place::<String>(format!("Platform@{location}"))),
    };
    let in_transit = b.place_nested::<Vehicle>("In Transit");
    let arrived = b.place::<String>("Arrived");
    for place in stations.places.into_iter().chain([in_transit]) {
        b.serializable(place);
    }
    for place in platforms.places.into_iter().chain([arrived]) {
        b.serializable(place);
    }
    b.port(stations.at(Location::Depot));
    b.param("destination", Destination(destination));

    b.seed(
        stations.at(Location::Depot),
        [Vehicle::with_params(
            "Bus 1",
            Kind::Bus,
            &templates,
            &cabins,
        )?],
    );
    b.seed(
        stations.at(Location::Harbour),
        [Vehicle::with_params(
            "Ferry 1",
            Kind::Ferry,
            &templates,
            &cabins,
        )?],
    );
    for (location, passengers) in WAITING {
        b.seed(
            platforms.at(location),
            passengers.iter().map(|name| name.to_string()),
        );
    }

    let board = Location::ALL.map(|location| {
        let station = stations.at(location);
        b.transition(
            format!("Board {location}"),
            (
                TakeArc::new(platforms.at(location)).named("passenger"),
                TakeArc::new(station)
                    .reaching([Reach::new("Door").passing_on("passenger")])
                    .named("vehicle"),
            ),
            (station.named("vehicle").passing_on("vehicle"),),
            // The passenger steps in at the door, and the vehicle is passed
            // on where it stands.
            |passenger: Lent<String>,
             vehicle: Lent<Vehicle>|
             -> Result<(PassOn<Vehicle>,), TransitError> {
                let door = vehicle.place("Door")?;
                vehicle.nets()[0].1.put_lent(door, passenger)?;
                Ok((vehicle.pass_on(),))
            },
        )
        .guard(Guard::function("can_board", ("vehicle",), can_board))
        .id()
    });
    let alight = Location::ALL.map(|location| {
        let station = stations.at(location);
        b.transition(
            format!("Alight {location}"),
            // The transition function removes the one passenger at the
            // door, and puts none there.
            (TakeArc::new(station)
                .reaching([Reach::new("Door").removes(1)])
                .named("vehicle"),),
            (
                arrived.named("arrived"),
                station.named("vehicle").passing_on("vehicle"),
            ),
            // The passenger nearest the door steps out, and has arrived; the
            // vehicle is passed on where it stands. The guard lets it alight
            // only with someone at the door.
            |vehicle: Lent<Vehicle>| -> Result<(String, PassOn<Vehicle>), TransitError> {
                let door = vehicle.place("Door")?;
                let passenger = {
                    let nets = vehicle.nets();
                    let cabin = &nets[0].1;
                    let (token, _) = cabin.tokens(door.id()).next().ok_or_else(|| {
                        TransitError::NobodyAtTheDoor {
                            vehicle: vehicle.name.clone(),
                        }
                    })?;
                    cabin.remove(door, token)?.clone()
                };
                Ok((passenger, vehicle.pass_on()))
            },
        )
        .guard(Guard::function("can_alight", ("vehicle",), can_alight))
        .id()
    });
    let depart = Location::ALL.map(|location| {
        let station = stations.at(location);
        b.transition(
            format!("Depart {location}"),
            (
                TakeArc::new(station).named("vehicle"),
                Param::<Destination>::named("destination"),
            ),
            (in_transit.named("in_transit"),),
            // The cabin is left as it is: every door is closed already,
            // which is what lets it depart. The vehicle with a destination
            // is a new token that carries the cabin on.
            move |vehicle: Lent<Vehicle>, to: Destination| {
                let destination = Some(to.0.unwrap_or(location.next()));
                let leaving = Vehicle {
                    destination,
                    ..vehicle.with_stand_in()
                };
                (vehicle.carry_on(leaving),)
            },
        )
        .guard(Guard::function("can_depart", ("vehicle",), can_depart))
        .id()
    });
    // One output arc into each station, a vehicle arriving along the one
    // for its destination: the transition function says where it arrives,
    // and the placement function `route_arrival` puts it along that arc.
    let arrivals = (
        stations.at(Location::Depot).named("depot").at_most(1),
        stations.at(Location::Central).named("central").at_most(1),
        stations.at(Location::Harbour).named("harbour").at_most(1),
        stations.at(Location::Airport).named("airport").at_most(1),
    );
    let arriving = [
        arrivals.0.arc_ref(),
        arrivals.1.arc_ref(),
        arrivals.2.arc_ref(),
        arrivals.3.arc_ref(),
    ];
    let arrive = b
        .transition(
            "Arrive",
            // The transition function removes every closed door, and puts
            // none back there.
            (TakeArc::new(in_transit)
                .reaching([
                    Reach::new("Doors Closed").removes_at_most_any(),
                    "Doors Open".into(),
                    "Announcements".into(),
                ])
                .named("vehicle"),),
            arrivals,
            (|vehicle: Lent<Vehicle>| -> Result<(Location, CarryOn<Vehicle>), TransitError> {
                let destination =
                    vehicle
                        .destination
                        .ok_or_else(|| TransitError::NoDestination {
                            vehicle: vehicle.name.clone(),
                        })?;
                let announcements = vehicle.place("Announcements")?;
                let open = vehicle.place("Doors Open")?;
                let closed = vehicle.place("Doors Closed")?;
                // The doors open here, in the city's own firing: opened by a
                // transition inside, they would leave `Depart` enabled
                // until the cabin had its turn.
                // Every closed door, in order, taken out and put back open,
                // as the firing lands.
                {
                    let nets = vehicle.nets();
                    let cabin = &nets[0].1;
                    let shut: Vec<TokenId> = cabin.tokens(closed.id()).map(|(id, _)| id).collect();
                    let mut doors = Vec::with_capacity(shut.len());
                    for door in shut {
                        doors.push(cabin.remove(closed, door)?.clone());
                    }
                    for door in doors {
                        cabin.put(open, door)?;
                    }
                    cabin.put(announcements, format!("Arrived at {destination}"))?;
                }
                // Arrived, it is going nowhere: a new token that carries the
                // cabin on.
                let standing = Vehicle {
                    destination: None,
                    ..vehicle.with_stand_in()
                };
                Ok((destination, vehicle.carry_on(standing)))
            })
            .placement_function(
                "route_arrival",
                move |(destination, arrived): (Location, CarryOn<Vehicle>)| {
                    Placement::new().along(&arriving[destination as usize], arrived)
                },
            ),
        )
        .id();

    // Of the lowest priority: the city signals once it has nothing else to fire.
    for location in Location::ALL {
        let station = stations.at(location);
        b.transition(
            format!("Signal {location}"),
            (TakeArc::new(station)
                .reaching(["Departure Signal"])
                .named("vehicle"),),
            (station.named("vehicle").passing_on("vehicle"),),
            // One signal for each door that is open; the vehicle is passed on
            // where it stands.
            |vehicle: Lent<Vehicle>| -> Result<(PassOn<Vehicle>,), TransitError> {
                let open = vehicle.place("Doors Open")?;
                let signal = vehicle.place("Departure Signal")?;
                {
                    let nets = vehicle.nets();
                    let cabin = &nets[0].1;
                    for _ in 0..cabin.tokens(open.id()).count() {
                        cabin.put(signal, "Close".to_owned())?;
                    }
                }
                Ok((vehicle.pass_on(),))
            },
        )
        .guard(Guard::function(
            "can_be_signalled",
            ("vehicle",),
            can_be_signalled,
        ))
        .priority(-1.0);
    }

    Ok(City {
        net: b.build()?,
        stations,
        platforms,
        in_transit,
        arrived,
        board,
        alight,
        depart,
        arrive,
    })
}

impl City {
    /// How many passengers the city is built with: everyone in [`WAITING`].
    pub fn passengers() -> usize {
        WAITING.iter().map(|(_, names)| names.len()).sum()
    }

    /// Whether everyone the city was built with is in `Arrived`.
    pub fn all_arrived(&self) -> bool {
        self.net.count(self.arrived.id()) >= City::passengers()
    }

    /// The cabin of the front vehicle at a station or in transit.
    pub fn inside(&self, place: PlaceRef<Vehicle>) -> Option<&Net> {
        front_cabin(&self.net, place)
    }

    /// The front vehicle at a station or in transit, typed.
    pub fn vehicle(&self, place: PlaceRef<Vehicle>) -> Option<(TokenId, &Vehicle)> {
        let (token, _) = self.net.tokens(place.id()).next()?;
        Some((token, self.net.token::<Vehicle>(place.id(), token)?))
    }

    /// Every vehicle in the city, station by station and then in transit,
    /// oldest first, with the place it is in.
    pub fn vehicles(&self) -> impl Iterator<Item = (PlaceRef<Vehicle>, TokenId, &Vehicle)> {
        self.stations
            .places
            .into_iter()
            .chain([self.in_transit])
            .flat_map(move |place| {
                self.net
                    .tokens(place.id())
                    .filter_map(move |(token, value)| {
                        Some((place, token, value.downcast_ref::<Vehicle>()?))
                    })
            })
    }
}
