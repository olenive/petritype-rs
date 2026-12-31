//! The nets the `parcel_runner` example carries, in a module of their own so
//! that the transcript tests can load the very same registry without a
//! process.
//!
//! It carries every conformance net in PROTOCOL.md §11's table, each
//! matching its Python twin, which the table names, so that both runners
//! replay the shared transcripts. Six are the core's own example nets, each
//! included from its `net.rs` under `petritype/examples` as it is:
//! `parcel-distribution`, `transit` (§12), `wildlife` (§13), `shop` and
//! `traffic-light` (§5.1), and `levels` (§12.7). The rest are written here,
//! from `turns` (§12.3) to `scrapyard`. Each is carried alone by its own
//! registry ([`levels_registry`] and the rest) for the transcripts over it
//! and by the example binary with the rest.

use petritype::Net;
use petritype_runner::{Hosting, LoadError, NetEntry, ParamSpec};
use serde::Deserialize;

/// The executor the conformance hosts hand the runner: threads of its own,
/// and what tells the workshop's `Ship` when its step has returned.
#[path = "executor.rs"]
pub mod executor;

/// The protocol's conformance net `parcel-distribution` (PROTOCOL.md §11):
/// parcels sorted, staged and dispatched, a truck taking the whole platform
/// through a reset arc with a least of 2 and the last truck held back by
/// inhibitor arcs while anything is still coming. The file is the core's
/// example (`petritype/examples/parcel_distribution/net.rs`), which depends
/// on `petritype` and `serde` only, for this.
#[path = "../../../petritype/examples/parcel_distribution/net.rs"]
#[allow(
    dead_code,
    reason = "the core example's file, of which the runner uses the net alone"
)]
pub mod parcel_distribution_net;

/// The parcel distribution net as loaded: parcels 1 to 7 in
/// `Receiving`, the one place a host may `inject` a parcel into, its port.
/// No parameters of either kind.
pub fn parcel_distribution(_: &petritype_runner::Params) -> Result<Net, LoadError> {
    parcel_distribution_net::build_parcel_distribution()
        .map(|centre| centre.net)
        .map_err(LoadError::from)
}

/// The protocol's conformance net `transit` (PROTOCOL.md §11): a city whose
/// vehicles carry nets of their own, the nested-nets net of §12, which runs
/// its journey under a plain `step` with nothing switched off. The file is
/// the core's example (`petritype/examples/transit/net.rs`), which depends
/// on `petritype`, `serde` and `serde_json` only so that it can be included
/// here as it is; whatever of it this binary does not call is there for the
/// core example and its tests.
#[path = "../../../petritype/examples/transit/net.rs"]
#[allow(
    dead_code,
    reason = "the core example's file, of which the runner uses the net alone"
)]
pub mod transit_net;

/// The city as loaded: one bus at `Depot` and one ferry at `Harbour`,
/// every door open, seven passengers on the platforms of `Depot`,
/// `Central` and `Harbour`, every transition switched on. Its one
/// parameter, `destination` (`null`, or a station every departure goes to
/// instead of the next on the loop), is a net parameter set with
/// `set_param`, and a load parameter too, its value as built, as the Python
/// factory's keyword is (`TransitParams`).
pub fn transit(params: TransitParams) -> Result<Net, LoadError> {
    transit_net::build_city_with(params.destination)
        .map(|city| city.net)
        .map_err(|error| LoadError::Other(error.to_string()))
}

/// `transit`'s load parameters: `destination`, a station's name or `null`,
/// decoded as the net parameter is, so a number is `invalid_params`.
#[derive(Deserialize)]
pub struct TransitParams {
    #[serde(default)]
    destination: Option<transit_net::Location>,
}

/// The `transit` entry, named and described as its Python twin is.
fn transit_entry() -> NetEntry {
    NetEntry::typed("transit", transit)
        .description("Vehicles board, carry and alight passengers")
        .param(ParamSpec::new("destination", "Option<Location>").default(serde_json::Value::Null))
        .hosting(Hosting::Manual)
}

/// The `transit` net alone, for the transcripts over it (PROTOCOL.md §11:
/// replayed against a runner carrying the transcript's own net alone).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn transit_registry() -> Vec<NetEntry> {
    vec![transit_entry()]
}

/// The protocol's conformance net `wildlife` (PROTOCOL.md §11): species
/// across habitats, each place declaring the keys `species`, `class`, `diet`
/// and `population`, and every transition but `Settle` a keyed arc (two
/// migrations taking the oldest bird, a spread and two declines taking the
/// species their filters name and putting it back changed). It is the keys net of §13. The file is
/// the core's example (`petritype/examples/wildlife/net.rs`), which depends
/// on `petritype`, `serde` and `serde_json` only, for this.
#[path = "../../../petritype/examples/wildlife/net.rs"]
#[allow(
    dead_code,
    reason = "the core example's file, of which the runner uses the net alone"
)]
pub mod wildlife_net;

/// The habitats as loaded: twenty species-in-a-habitat, four to
/// each of the five habitats, nothing migrating. Its parameters, `season`
/// (`"Autumn"`) and `spread_threshold` (`200`), are net parameters set with
/// `set_param`, not load parameters, so the entry declares none.
pub fn wildlife(_: &petritype_runner::Params) -> Result<Net, LoadError> {
    wildlife_net::build_wildlife()
        .map(|wildlife| wildlife.net)
        .map_err(LoadError::from)
}

/// The `wildlife` entry, named and described as its Python twin is.
fn wildlife_entry() -> NetEntry {
    NetEntry::new("wildlife", wildlife)
        .description("Species migrate, spread and decline across habitats")
        .hosting(Hosting::Manual)
}

/// The `wildlife` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn wildlife_registry() -> Vec<NetEntry> {
    vec![wildlife_entry()]
}

/// The protocol's conformance net `shop` (PROTOCOL.md §11), hosted 24/7:
/// orders priced with whatever promotions are running, through a survey
/// arc, an input arc that accepts an empty place, `"does": "read"` with
/// `"count": "all"` on the wire (§5.1). The file is the core's example
/// (`petritype/examples/shop/net.rs`), which depends on `petritype` and
/// `serde` only, for this.
#[path = "../../../petritype/examples/shop/net.rs"]
#[allow(
    dead_code,
    reason = "the core example's file, of which the runner uses the net alone"
)]
pub mod shop_net;

/// The shop as loaded: empty everywhere, `Orders` and `Promotions` the
/// places a host may `inject` an order or a promotion into, its ports. No
/// parameters of either kind.
pub fn shop(_: &petritype_runner::Params) -> Result<Net, LoadError> {
    shop_net::build_shop()
        .map(|shop| shop.net)
        .map_err(LoadError::from)
}

/// The `shop` entry, named and described as its Python twin is.
fn shop_entry() -> NetEntry {
    NetEntry::new("shop", shop)
        .description("Price orders with whatever promotions are running")
        .hosting(Hosting::Continuous)
}

/// The `shop` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn shop_registry() -> Vec<NetEntry> {
    vec![shop_entry()]
}

/// The protocol's conformance net `traffic-light` (PROTOCOL.md §11): cars
/// waiting at a light that cycles red, green and amber, every one of them
/// going in one firing of `Go` while it is green, through a reset arc,
/// which accepts an empty place, `"list_of": "all"` with `"at_least": 0` on
/// the wire (§5.1); `Go` reads the light through a read arc, and `Change`
/// moves it on. It declares four controls, `car`, `change`, `hold` and `release`, which `press` runs,
/// and gives the light's token a fill, which fills its place (§5.1). The file is
/// the core's example (`petritype/examples/traffic_light/net.rs`), which
/// depends on `petritype` and `serde` only, for this.
#[path = "../../../petritype/examples/traffic_light/net.rs"]
#[allow(
    dead_code,
    reason = "the core example's file, of which the runner uses the net alone"
)]
pub mod traffic_light_net;

/// The light as loaded: red (`"red"` on the wire) in `Light`, nobody
/// waiting, `Waiting` the one place a host may `inject` a car's name into,
/// its port. No parameters of either kind. The net never comes to rest: `Change`
/// is always enabled.
pub fn traffic_light(_: &petritype_runner::Params) -> Result<Net, LoadError> {
    traffic_light_net::build_traffic_light()
        .map(|light| light.net)
        .map_err(LoadError::from)
}

/// The `traffic-light` entry, named and described as its Python twin is.
fn traffic_light_entry() -> NetEntry {
    NetEntry::new("traffic-light", traffic_light)
        .description(
            "Cars wait at a light that cycles red, green and amber, and all go when it turns green",
        )
        .hosting(Hosting::Manual)
}

/// The `traffic-light` net alone, for the transcripts over it (PROTOCOL.md
/// §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn traffic_light_registry() -> Vec<NetEntry> {
    vec![traffic_light_entry()]
}

/// The protocol's conformance net `turns` (PROTOCOL.md §11, §12.3): places
/// that hold nets, whose nets launch in turn with the net around them, a
/// second level, and a place whose nets are driven,
/// so that a transcript shows which transition each `fire` fires. Its
/// names, places, transitions, templates and seed match its Python twin's,
/// `tests/protocol_nets/turns.py`. Every transition function
/// passes its job on unchanged, and every token is an integer or a net.
pub mod turns {
    use std::error::Error;

    use petritype::{Lent, Net, NetBuilder, Params, TakeArc, Templates};
    use petritype_runner::LoadError;

    /// The parameters that build a worker with `jobs` jobs.
    fn jobs(jobs: i64) -> Params {
        let mut params = Params::new();
        params.insert("jobs".into(), jobs.into());
        params
    }

    /// The template `Worker`: `Todo -Work-> Done`, both of integers, `Work`
    /// taking the front of `Todo` and putting it into `Done`. Built with
    /// `jobs` *n*, it holds `0` up to *n* less one in `Todo`, in that order;
    /// with none, nothing.
    fn worker(params: &Params) -> Result<Net, petritype::BuildError> {
        let jobs = params
            .get("jobs")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0);
        let mut b = NetBuilder::new();
        let todo = b.place::<i64>("Todo");
        let done = b.place::<i64>("Done");
        b.serializable(todo);
        b.serializable(done);
        b.seed(todo, 0..jobs);
        b.transition(
            "Work",
            (TakeArc::new(todo).named("job"),),
            (done.named("job").passing_on("job"),),
            |job: Lent<i64>| (job.pass_on(),),
        );
        b.build()
    }

    /// The template `Team`: `Todo -Plan-> Done` as a worker's, holding `0`,
    /// and `Helpers`, a place of nets, holding one worker with two jobs.
    /// The net knows both templates, as
    /// the net around it does.
    fn team(_: &Params) -> Result<Net, Box<dyn Error + Send + Sync>> {
        let templates = templates();
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let todo = b.place::<i64>("Todo");
        let done = b.place::<i64>("Done");
        let helpers = b.place_nested::<Net>("Helpers");
        b.serializable(todo);
        b.serializable(done);
        b.serializable(helpers);
        b.seed(todo, [0]);
        b.seed(helpers, [templates.build("Worker", &jobs(2))?]);
        b.transition(
            "Plan",
            (TakeArc::new(todo).named("job"),),
            (done.named("job").passing_on("job"),),
            |job: Lent<i64>| (job.pass_on(),),
        );
        Ok(b.build()?)
    }

    /// `Worker` and `Team`, each under its name, which every place of nets
    /// here is built and restored from.
    pub fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Worker", worker).register("Team", team);
        templates
    }

    /// The net as loaded: `Pool` two workers, one with two jobs and one with
    /// one, `Crew` one team, `Shelf`, whose nets are driven, one worker with
    /// five, `Inbox` `0`, `1` and `2`, `Outbox` nothing, and `Forward` from
    /// `Inbox` to `Outbox`. A token of a place of nets is a net, so its one
    /// inner net is named `""`.
    pub fn turns(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let templates = templates();
        let build = |name: &str, params: &Params| {
            templates
                .build(name, params)
                .map_err(|error| LoadError::Other(error.to_string()))
        };
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let pool = b.place_nested::<Net>("Pool");
        let crew = b.place_nested::<Net>("Crew");
        let shelf = b.place_nested::<Net>("Shelf");
        let inbox = b.place::<i64>("Inbox");
        let outbox = b.place::<i64>("Outbox");
        for place in [pool, crew, shelf] {
            b.serializable(place);
        }
        b.autonomous(shelf, false);
        b.serializable(inbox);
        b.serializable(outbox);
        b.seed(
            pool,
            [build("Worker", &jobs(2))?, build("Worker", &jobs(1))?],
        );
        b.seed(crew, [build("Team", &Params::new())?]);
        b.seed(shelf, [build("Worker", &jobs(5))?]);
        b.seed(inbox, 0..3);
        b.transition(
            "Forward",
            (TakeArc::new(inbox).named("job"),),
            (outbox.named("job").passing_on("job"),),
            |job: Lent<i64>| (job.pass_on(),),
        );
        Ok(b.build()?)
    }
}

/// The `turns` entry, named and described as its Python twin is.
fn turns_entry() -> NetEntry {
    NetEntry::new("turns", turns::turns)
        .description("A net and the nets inside it launch in turn, but for a driven one")
        .hosting(Hosting::Manual)
}

/// The `turns` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn turns_registry() -> Vec<NetEntry> {
    vec![turns_entry()]
}

/// The protocol's conformance net `levels` (PROTOCOL.md §11, §12.7): a
/// world with two levels built from one template, a hero entering a level
/// through one port place and leaving through another, and a level's
/// reward its net parameter. The file is the core's example
/// (`petritype/examples/levels/net.rs`), which depends on `petritype` and
/// `serde` only, for this.
#[path = "../../../petritype/examples/levels/net.rs"]
#[allow(
    dead_code,
    reason = "the core example's file, of which the runner uses the net alone"
)]
pub mod levels_net;

/// The world as loaded: Ada, Bram and Cato at `Door`, `Level 1` and
/// `Level 2` each holding a `Level`, and `Outside`. The world
/// marks no port and is encapsulated, so a host's `inject` by the pair of
/// a level's port on the world is refused (`encapsulated_net`). No
/// parameters of either kind: a level's `reward` is fixed by its template.
pub fn levels(_: &petritype_runner::Params) -> Result<Net, LoadError> {
    levels_net::build_levels().map_err(|error| LoadError::Other(error.to_string()))
}

/// The world of [`levels`] declared exposed, which the conformance net is
/// not: for this runner's own tests, which put a hero into a level's port
/// by the pair on the world. The example binary does not carry it.
#[allow(
    dead_code,
    reason = "for this crate's tests; the binary does not carry it"
)]
pub fn exposed_levels(_: &petritype_runner::Params) -> Result<Net, LoadError> {
    let mut b =
        levels_net::levels_builder().map_err(|error| LoadError::Other(error.to_string()))?;
    b.exposed();
    Ok(b.build()?)
}

/// The `levels` entry, named and described as its Python twin is.
fn levels_entry() -> NetEntry {
    NetEntry::new("levels", levels)
        .description(
            "Heroes clear two levels built from one template, entering by the lobby and leaving by the exit hall",
        )
        .hosting(Hosting::Manual)
}

/// The `levels` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn levels_registry() -> Vec<NetEntry> {
    vec![levels_entry()]
}

/// The protocol's conformance net `groups` (PROTOCOL.md §11, §5.1): letters
/// sorted in the group `Sorting` and packed in the group `Packing` into the
/// port `Tray` of the subnet place `Box`, whose subnet seals them in a
/// group of its own, `Sealing`, so that a transcript shows `groups` and
/// `group` in the topology of a net and of an inner net. Its names, places,
/// transitions, groups, template and seed match its Python twin's,
/// `tests/protocol_nets/groups.py`. Every transition function hands its
/// letter on unchanged, and none fails.
pub mod groups {
    use petritype::{Lent, Net, NetBuilder, Params, TakeArc, Templates};
    use petritype_runner::LoadError;

    /// The template `Box`: `Tray -Seal-> Sealed`, both of strings and
    /// serializable, `Tray` its port, and `Tray` and `Seal` in its one
    /// group, `Sealing`. No parameters, no tokens.
    fn sealing_box(_: &Params) -> Result<Net, petritype::BuildError> {
        let mut b = NetBuilder::new();
        let sealing = b.group("Sealing");
        let tray = b.place::<String>("Tray");
        let sealed = b.place::<String>("Sealed");
        b.serializable(tray);
        b.serializable(sealed);
        b.port(tray);
        b.in_group(sealing, tray);
        b.transition(
            "Seal",
            (TakeArc::new(tray).named("letter"),),
            (sealed.named("letter").passing_on("letter"),),
            |letter: Lent<String>| (letter.pass_on(),),
        )
        .group(sealing);
        b.build()
    }

    /// `Box`, under its name, which builds the box's net and stamps it.
    pub fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Box", sealing_box);
        templates
    }

    /// The net as loaded: `Inbox` holding `"Letter"`, in no group;
    /// `Sorted`, empty, in `Sorting`; and `Box`, a subnet place in
    /// `Packing` holding a `Box`. `Sort`, in `Sorting`, takes
    /// the letter from `Inbox` into `Sorted`, and `Pack`, in `Packing`, from
    /// `Sorted` into the box's `Tray`.
    pub fn groups(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let templates = templates();
        let the_box = templates
            .build("Box", &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))?;
        let mut b = NetBuilder::new();
        let sorting = b.group("Sorting");
        let packing = b.group("Packing");
        let inbox = b.place::<String>("Inbox");
        let sorted = b.place::<String>("Sorted");
        let box_place = b.subnet_place("Box", the_box);
        b.serializable(inbox);
        b.serializable(sorted);
        b.in_group(sorting, sorted);
        b.in_group(packing, box_place);
        let tray = b.port_of::<String>(box_place, "Tray");
        b.seed(inbox, ["Letter".to_owned()]);
        b.transition(
            "Sort",
            (TakeArc::new(inbox).named("letter"),),
            (sorted.named("letter").passing_on("letter"),),
            |letter: Lent<String>| (letter.pass_on(),),
        )
        .group(sorting);
        b.transition(
            "Pack",
            (TakeArc::new(sorted).named("letter"),),
            (tray.named("letter").passing_on("letter"),),
            |letter: Lent<String>| (letter.pass_on(),),
        )
        .group(packing);
        Ok(b.build()?)
    }
}

/// The `groups` entry, named and described as its Python twin is.
fn groups_entry() -> NetEntry {
    NetEntry::new("groups", groups::groups)
        .description(
            "Letters are sorted in one group and packed in another, into a box that seals them in a group of its own",
        )
        .hosting(Hosting::Manual)
}

/// The `groups` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn groups_registry() -> Vec<NetEntry> {
    vec![groups_entry()]
}

/// The protocol's conformance net `workshop` (PROTOCOL.md §11, §6.3,
/// §12.7): pots glazed on a bench and unloaded from a kiln through its
/// port, where a cracked pot fails the firing that holds it, so that a
/// transcript shows a failed firing that puts its token back, also for a
/// firing that took its token from a port place; a pot moulded whose result
/// its output arc refuses, a failure of kind `result`; and a pot
/// that dries far longer than its transition's real-time limit, a failure
/// of kind `timed_out` whose function is abandoned and holds the net until
/// it returns, and a cracked one whose abandoned function then panics; and
/// a pot packed while the workshop runs, whose reserved
/// firing a cancel ends without stopping the run and whose launch, for a
/// cracked pot, fails and stops it. Its names, places, transitions,
/// template and seed match its Python twin's,
/// `tests/protocol_nets/workshop.py`.
///
/// The workshop reads real time from a source of its own
/// ([`ManualTime`](petritype::ManualTime)), which stands still at
/// [`opening`](workshop::opening) until a drying pot moves it, so that how
/// `Dry` fails does not depend on how fast the machine is. `Dry`'s
/// transition function, once begun, moves that source on by
/// [`DRYING`](workshop::DRYING), past its real-time limit of
/// [`DRY_LIMIT`](workshop::DRY_LIMIT): its firing has run out of time while
/// the function runs, and the function is abandoned. The function then
/// cools for [`COOLING`](workshop::COOLING) of the machine's time, so that
/// it still runs while the host asks for the state and fires again, and
/// returns, or, for a cracked pot, panics. `Ship`'s async function, for a
/// lost pot, has the source moved on by [`LOST_FOR`](workshop::LOST_FOR),
/// past its limit of [`SHIP_LIMIT`](workshop::SHIP_LIMIT), once its first
/// step has returned and its task waits for what never comes
/// ([`Steps`](crate::nets::executor::Steps)), so that the call that notices
/// stops it while it waits. So no function can find its limit passed before
/// it begins, and no limit but `Dry`'s and `Ship`'s is ever reached.
pub mod workshop {
    use std::collections::HashSet;
    use std::fmt;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    use petritype::{
        Clock, Lent, Loan, ManualTime, Net, NetBuilder, Out, Params, PassOn, TakeArc, Templates,
    };
    use petritype_runner::LoadError;

    use super::executor::Steps;

    /// How far a drying pot moves the workshop's real time on.
    pub const DRYING: Duration = Duration::from_millis(550);

    /// The most real time a firing of `Dry` may take.
    pub const DRY_LIMIT: Duration = Duration::from_millis(50);

    /// How long, in the machine's time, a dried pot cools in its abandoned
    /// transition function.
    pub const COOLING: Duration = Duration::from_millis(1000);

    /// The most real time a firing of `Ship` may take.
    pub const SHIP_LIMIT: Duration = Duration::from_millis(50);

    /// How far a lost pot's function has the workshop's real time moved
    /// on, once it waits.
    pub const LOST_FOR: Duration = Duration::from_millis(550);

    /// Where the workshop's source of real time stands until a pot dries:
    /// 2026-12-14T08:00:00Z.
    pub fn opening() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_235_200)
    }

    /// Why a firing failed: the pot it held, whose text begins with
    /// `"Cracked"`, broke.
    #[derive(Debug)]
    pub struct Cracked(pub String);

    impl fmt::Display for Cracked {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{} broke", self.0)
        }
    }

    impl std::error::Error for Cracked {}

    /// The transition function of `Glaze`, `Unload` and `Pack`: a cracked
    /// pot fails the firing, and any other is passed on unchanged.
    fn handle(pot: Lent<'_, String>) -> Result<(PassOn<String>,), Cracked> {
        if pot.starts_with("Cracked") {
            Err(Cracked((*pot).clone()))
        } else {
            Ok((pot.pass_on(),))
        }
    }

    /// Why a try of `Polish` failed: its pot broke, or its coat did not take
    /// and the pot needs another.
    #[derive(Debug)]
    pub enum Unpolished {
        /// The pot broke.
        Cracked(Cracked),
        /// The coat of this pot did not take.
        Streaky(String),
    }

    impl fmt::Display for Unpolished {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Unpolished::Cracked(cracked) => cracked.fmt(f),
                Unpolished::Streaky(pot) => write!(f, "{pot} needs another coat"),
            }
        }
    }

    impl std::error::Error for Unpolished {}

    /// `Polish`'s transition function, which knows the pots it has coated
    /// once, for one net: a cracked pot breaks, and any other is passed on
    /// at its second coat.
    fn polishing() -> impl Fn(Lent<'_, String>) -> Result<(PassOn<String>,), Unpolished> {
        let coated: Arc<Mutex<HashSet<String>>> = Arc::default();
        move |pot: Lent<'_, String>| {
            if pot.starts_with("Cracked") {
                return Err(Unpolished::Cracked(Cracked((*pot).clone())));
            }
            if coated.lock().unwrap().insert((*pot).clone()) {
                return Err(Unpolished::Streaky((*pot).clone()));
            }
            Ok((pot.pass_on(),))
        }
    }

    /// `Dry`'s transition function, on the workshop's source of real time:
    /// the pot, passed on once it has dried, long after its firing ran out
    /// of time, and cooled; a cracked pot, whose text begins with
    /// `"Cracked"`, breaks as it cools, a panic, as its Python twin raises.
    fn dry(source: ManualTime) -> impl Fn(Lent<'_, String>) -> (PassOn<String>,) {
        move |pot: Lent<'_, String>| {
            source.move_on(DRYING);
            std::thread::sleep(COOLING);
            if pot.starts_with("Cracked") {
                panic!("{} broke as it cooled", *pot);
            }
            (pot.pass_on(),)
        }
    }

    /// `Mould`'s transition function: the pot it took, passed on along
    /// `pot`, an arc of new tokens, so its result cannot be placed. (The
    /// Python twin gives it along an arc `Mould` does not have, which a
    /// result by position cannot name; the wire sees the same failure, of
    /// kind `result`.)
    fn mould(pot: Lent<'_, String>) -> (Out<String>,) {
        (Out::from(pot.pass_on()),)
    }

    /// The template `Kiln`: one place, `Hatch`, its port, of strings and
    /// serializable, and no transition. No parameters, no tokens.
    fn kiln(_: &Params) -> Result<Net, petritype::BuildError> {
        let mut b = NetBuilder::new();
        let hatch = b.place::<String>("Hatch");
        b.serializable(hatch);
        b.port(hatch);
        b.build()
    }

    /// `Kiln`, under its name, which builds the kiln's net and stamps it.
    pub fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Kiln", kiln);
        templates
    }

    /// The net as loaded: `Bench`, `Kiln` (a subnet place holding a
    /// `Kiln`), `Shelf`, `Clay`, `Rack`, `Crate`, `Rough` and
    /// `Sent`, every place empty.
    /// `Dry` takes a pot from the rack, with a real-time limit of
    /// [`DRY_LIMIT`], and, since a pot that dries is waited for, not
    /// worked on, ten calls of its transition function are counted for each
    /// of a run's threads, each running on a thread of its own
    /// (`per_thread`); `Mould` one from the clay; `Glaze` one from the
    /// bench and `Unload` one from the kiln's `Hatch`; each puts it on the
    /// shelf, `Mould` trying elsewhere. `Pack`, declared last, takes a pot
    /// from the shelf into the crate, its transition function inline, and
    /// waits for its launch, so that a running workshop, which is `"24/7"`
    /// and idles at rest, reserves it and leaves the launch to the host.
    /// `Polish`, after it, takes a pot from `Rough` and passes it on to the
    /// shelf, its function inline; it has 2 tries, its wait the default,
    /// and is switched off when a firing of it fails. `Ship`, declared
    /// last, takes a pot from the crate and passes it on to `Sent`; its
    /// function is async, with a real-time limit of [`SHIP_LIMIT`], and
    /// passes a pot on at once, but for one whose text begins with
    /// `"Lost"`, which waits for what never comes, `steps` having real time
    /// moved on by [`LOST_FOR`] once its first step has returned. `Dry` and
    /// `Mould` are declared first, so each is the one a step chooses once
    /// its place has a pot.
    ///
    /// `Bench` is the workshop's port, where pots come in, and the workshop
    /// is declared exposed, so that a transcript's `inject` addressed to the
    /// kiln by path lands at `Hatch`, the kiln's port: an encapsulated net shields
    /// the nets inside it from the program and the runner (PROTOCOL.md §6.4).
    ///
    /// Its clock is the real one, read from a source of its own that stands
    /// at [`opening`] until a drying pot moves it.
    pub fn workshop(_: &petritype_runner::Params, steps: &Steps) -> Result<Net, LoadError> {
        let templates = templates();
        let the_kiln = templates
            .build("Kiln", &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))?;
        let source = ManualTime::new(opening());
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(source.clone()));
        let bench = b.place::<String>("Bench");
        let kiln_place = b.subnet_place("Kiln", the_kiln);
        let shelf = b.place::<String>("Shelf");
        let clay = b.place::<String>("Clay");
        let rack = b.place::<String>("Rack");
        let crate_place = b.place::<String>("Crate");
        let rough = b.place::<String>("Rough");
        let sent = b.place::<String>("Sent");
        for place in [bench, shelf, clay, rack, crate_place, rough, sent] {
            b.serializable(place);
        }
        b.port(bench);
        b.exposed();
        let hatch = b.port_of::<String>(kiln_place, "Hatch");
        b.transition(
            "Dry",
            (TakeArc::new(rack).named("pot"),),
            (shelf.named("pot").passing_on("pot"),),
            dry(source.clone()),
        )
        .real_time_limit(DRY_LIMIT)
        .per_thread(10);
        b.transition(
            "Mould",
            (TakeArc::new(clay).named("pot"),),
            (shelf.named("pot"),),
            mould,
        );
        for (name, from) in [("Glaze", bench), ("Unload", hatch)] {
            b.transition(
                name,
                (TakeArc::new(from).named("pot"),),
                (shelf.named("pot").passing_on("pot"),),
                handle,
            );
        }
        b.transition(
            "Pack",
            (TakeArc::new(shelf).named("pot"),),
            (crate_place.named("pot").passing_on("pot"),),
            handle,
        )
        .inline()
        .waits_for_launch();
        b.transition(
            "Polish",
            (TakeArc::new(rough).named("pot"),),
            (shelf.named("pot").passing_on("pot"),),
            polishing(),
        )
        .inline()
        .tries(2)
        .switched_off_when_failed(true);
        let steps = steps.clone();
        b.transition_async(
            "Ship",
            (TakeArc::new(crate_place).named("pot"),),
            (sent.named("pot").passing_on("pot"),),
            move |pot: Loan<String>| {
                let (source, steps) = (source.clone(), steps.clone());
                async move {
                    if pot.starts_with("Lost") {
                        // A van that never comes: real time moves on past
                        // the limit once this step has returned, the task
                        // waiting.
                        steps.after_this_step(move || source.move_on(LOST_FOR));
                        std::future::pending::<()>().await;
                    }
                    (pot.pass_on(),)
                }
            },
        )
        .real_time_limit(SHIP_LIMIT);
        Ok(b.build()?)
    }

    /// The workshop's factory, its `Ship` told by `steps` when its step has
    /// returned.
    pub fn factory(
        steps: Steps,
    ) -> impl Fn(&petritype_runner::Params) -> Result<Net, LoadError> + Send + Sync + 'static {
        move |params| workshop(params, &steps)
    }
}

/// The `workshop` entry, named and described as its Python twin is, whose
/// net `factory` builds: [`workshop::workshop`], or for a test that net
/// set to run differently.
fn workshop_entry(
    factory: impl Fn(&petritype_runner::Params) -> Result<Net, LoadError> + Send + Sync + 'static,
) -> NetEntry {
    NetEntry::new("workshop", factory)
        .description(
            "Pots are glazed on a bench and unloaded from a kiln, and a cracked pot fails the firing that holds it",
        )
        .hosting(Hosting::Continuous)
}

/// The `workshop` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn workshop_registry(steps: &executor::Steps) -> Vec<NetEntry> {
    workshop_registry_built_by(workshop::factory(steps.clone()))
}

/// The `workshop` net alone, as [`workshop_registry`] carries it, built by
/// `factory`: for a test that changes how the net runs and not what it is.
#[allow(
    dead_code,
    reason = "for the tests; the binary carries every net by `registry`"
)]
pub fn workshop_registry_built_by(
    factory: impl Fn(&petritype_runner::Params) -> Result<Net, LoadError> + Send + Sync + 'static,
) -> Vec<NetEntry> {
    vec![workshop_entry(factory)]
}

/// The protocol's conformance net `cellar` (PROTOCOL.md §11, §12.7, §13):
/// bottles on a rack in a cellar, a subnet place whose one port the net
/// around it reaches from outside, so that a transcript shows a port's
/// tokens read, changed and filtered by that net. Its names, places,
/// transition, key, template and seed match its Python twin's,
/// `tests/protocol_nets/cellar.py`.
pub mod cellar {
    use petritype::{Lent, Net, NetBuilder, Params, ReadArc, TakeArc, Templates};
    use petritype_runner::LoadError;
    use serde::{Deserialize, Serialize};

    /// A bottle, and how many years it has aged.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Bottle {
        pub name: String,
        pub years: i64,
    }

    /// A bottle's key, which every place of bottles declares: its `years`.
    fn years(bottle: &Bottle) -> i64 {
        bottle.years
    }

    /// The template `Cellar`: one place, `Rack`, its port, holding Rioja at
    /// 0 years, and no transition. No parameters.
    fn cellar_net(_: &Params) -> Result<Net, petritype::BuildError> {
        let mut b = NetBuilder::new();
        let rack = b.place::<Bottle>("Rack");
        b.serializable(rack);
        b.key(rack, "years", years);
        b.port(rack);
        b.seed(
            rack,
            [Bottle {
                name: "Rioja".to_owned(),
                years: 0,
            }],
        );
        b.build()
    }

    /// `Cellar`, under its name, which builds the cellar's net and stamps
    /// it.
    pub fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Cellar", cellar_net);
        templates
    }

    /// The net as loaded: `Table`, holding Claret at 4 years, and
    /// `Cellar`, a subnet place holding a `Cellar`. `Age`
    /// takes the bottle at the front of the cellar's `Rack` and puts back
    /// a new bottle a year older, the newest in the rack, so it is enabled
    /// whenever the rack holds a bottle. `Inspect` reads the bottle at the
    /// front of the rack and waits for its launch, so that a reservation
    /// holds a port's token from outside; its transition function produces
    /// nothing.
    ///
    /// The house is declared exposed, so that a transcript's `inject` by the
    /// pair on the house brings a bottle into the rack: an encapsulated net refuses
    /// a write from outside at the pair of a subnet's port, which is never
    /// one of its own ports. The cellar is encapsulated and takes the bottle
    /// because `Rack` is its port.
    pub fn cellar(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let templates = templates();
        let the_cellar = templates
            .build("Cellar", &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))?;
        let mut b = NetBuilder::new();
        let table = b.place::<Bottle>("Table");
        let cellar_place = b.subnet_place("Cellar", the_cellar);
        b.serializable(table);
        b.key(table, "years", years);
        b.exposed();
        let rack = b.port_of::<Bottle>(cellar_place, "Rack");
        b.seed(
            table,
            [Bottle {
                name: "Claret".to_owned(),
                years: 4,
            }],
        );
        b.transition(
            "Age",
            (TakeArc::new(rack).named("bottle"),),
            (rack.named("bottle"),),
            |bottle: Lent<Bottle>| {
                (Bottle {
                    years: bottle.years + 1,
                    ..(*bottle).clone()
                },)
            },
        );
        b.transition(
            "Inspect",
            (ReadArc::new(rack).named("bottle"),),
            (),
            |_: &Bottle| {},
        )
        .waits_for_launch();
        Ok(b.build()?)
    }
}

/// The `cellar` entry, named and described as its Python twin is.
fn cellar_entry() -> NetEntry {
    NetEntry::new("cellar", cellar::cellar)
        .description("Bottles age on a rack in a cellar that the house reaches through its port")
        .hosting(Hosting::Manual)
}

/// The `cellar` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn cellar_registry() -> Vec<NetEntry> {
    vec![cellar_entry()]
}

/// The protocol's conformance net `harbour` (PROTOCOL.md §11, §12.1,
/// §12.6, §12.7): ships that are nets of their own, each holding a subnet
/// place, so that a transcript shows a subnet inside a net that a token
/// carries, its path through the token's step, its path as the token moves,
/// and its end when the token is consumed. Its names, places, transitions,
/// templates and seed match its Python twin's,
/// `tests/protocol_nets/harbour.py`. Every transition function hands its
/// token on unchanged, and none fails.
pub mod harbour {
    use std::error::Error;

    use petritype::{Filter, Lent, Net, NetBuilder, Params, TakeArc, Templates};
    use petritype_runner::LoadError;

    /// The template `Hold`: `Hatch -Settle-> Bay`, both of strings,
    /// serializable and empty, `Hatch` its port, `Settle` waiting for its
    /// launch. No parameters.
    fn hold(_: &Params) -> Result<Net, petritype::BuildError> {
        let mut b = NetBuilder::new();
        let hatch = b.place::<String>("Hatch");
        let bay = b.place::<String>("Bay");
        b.serializable(hatch);
        b.serializable(bay);
        b.port(hatch);
        b.transition(
            "Settle",
            (TakeArc::new(hatch).named("crate"),),
            (bay.named("crate").passing_on("crate"),),
            |cargo: Lent<String>| (cargo.pass_on(),),
        )
        .waits_for_launch();
        b.build()
    }

    /// The template `Ship`: `Deck`, of strings and serializable, holding
    /// `"Crate"`, and `Hold`, a subnet place holding a `Hold`;
    /// `Stow` takes the crate from the deck into the hold's `Hatch`. No
    /// parameters.
    fn ship(holds: &Templates) -> Result<Net, Box<dyn Error + Send + Sync>> {
        let mut b = NetBuilder::new();
        b.templates(holds);
        let deck = b.place::<String>("Deck");
        let hold_place = b.subnet_place("Hold", holds.build("Hold", &Params::new())?);
        b.serializable(deck);
        let hatch = b.port_of::<String>(hold_place, "Hatch");
        b.seed(deck, ["Crate".to_owned()]);
        b.transition(
            "Stow",
            (TakeArc::new(deck).named("crate"),),
            (hatch.named("crate").passing_on("crate"),),
            |cargo: Lent<String>| (cargo.pass_on(),),
        );
        Ok(b.build()?)
    }

    /// `Hold` and `Ship`, each under its name, which build and stamp the
    /// ship's net and its hold's, and which the places of ships restore
    /// from.
    pub fn templates() -> Templates {
        let mut holds = Templates::new();
        holds.register("Hold", hold);
        let mut templates = holds.clone();
        templates.register("Ship", move |_: &Params| ship(&holds));
        templates
    }

    /// No crate is on the ship's deck, nor waits in the hatch of its hold.
    fn ready(ship: &Net) -> bool {
        let empty = |net: &Net, place: &str| {
            let place = net.place_named(place).expect("a place of the ship's");
            net.count(place) == 0
        };
        let hold = ship.place_named("Hold").expect("a ship has a hold");
        let hold = ship.subnet(hold).expect("a subnet place");
        empty(ship, "Deck") && empty(hold, "Hatch")
    }

    /// The net as loaded: `Quay`, a place of nets holding one ship,
    /// and `Sea`, a place of nets holding none. `Sail`
    /// takes the ship from the quay and puts it to sea, its nets going with
    /// it, once the filter of its arc finds the ship [`ready`], and `Scrap`
    /// takes it from the sea and puts nothing back,
    /// cancelling what is reserved in its nets. A token
    /// of a place of nets is a net, so its one inner net is named `""`.
    pub fn harbour(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let templates = templates();
        let the_ship = templates
            .build("Ship", &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))?;
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let quay = b.place_nested::<Net>("Quay");
        let sea = b.place_nested::<Net>("Sea");
        b.serializable(quay);
        b.serializable(sea);
        b.seed(quay, [the_ship]);
        b.transition(
            "Sail",
            (TakeArc::new(quay)
                .filter(Filter::function("ready", ready))
                .named("ship"),),
            (sea.named("ship").passing_on("ship"),),
            |ship: Lent<Net>| (ship.pass_on(),),
        );
        b.transition(
            "Scrap",
            (TakeArc::new(sea).cancels_reserved().named("ship"),),
            (),
            |_: Lent<Net>| {},
        );
        Ok(b.build()?)
    }
}

/// The `harbour` entry, named and described as its Python twin is.
fn harbour_entry() -> NetEntry {
    NetEntry::new("harbour", harbour::harbour)
        .description("A ship stows its crate in its hold, sails and is scrapped")
        .hosting(Hosting::Manual)
}

/// The `harbour` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn harbour_registry() -> Vec<NetEntry> {
    vec![harbour_entry()]
}

/// The protocol's conformance net `odd-names` (PROTOCOL.md §2, §11, §12.1):
/// places, transitions, a port, a subnet place and a template whose names
/// each hold a slash, a hash, a space and a double quote, so that a
/// transcript shows such names addressed by path and carried in requests,
/// results, notifications and the log, compared exactly as given. Its
/// names, places, transitions, template and seed match its Python twin's,
/// `tests/protocol_nets/odd_names.py`. Every transition function hands its
/// memo on unchanged, and none fails.
pub mod odd_names {
    use petritype::{Lent, Net, NetBuilder, Params, TakeArc, Templates};
    use petritype_runner::LoadError;

    /// The outer net's place that holds the memo.
    pub const INBOX: &str = r#"Inbox #1 / "new""#;
    /// The subnet place.
    pub const CABINET: &str = r#"Cabinet "C" #2/3"#;
    /// The subnet's port, whose apostrophe is U+0027.
    pub const TRAY: &str = r#"Clerk's tray #4 / "in""#;
    /// The subnet's other place.
    pub const FOLDER: &str = r#"Folder "D" #5/6"#;
    /// The outer net's transition, from the inbox into the port.
    pub const FILE_IT: &str = r#"File it #1 / "now""#;
    /// The subnet's transition, from the port into the folder.
    pub const SORT: &str = r#"Sort #2 / "A-Z""#;
    /// The template that builds the subnet.
    pub const TEMPLATE: &str = r#"Cabinet #9 / "steel""#;

    /// The template [`TEMPLATE`]: the port [`TRAY`] and then [`FOLDER`],
    /// both of strings, serializable and empty, with [`SORT`] from one to
    /// the other. No parameters.
    fn cabinet(_: &Params) -> Result<Net, petritype::BuildError> {
        let mut b = NetBuilder::new();
        let tray = b.place::<String>(TRAY);
        let folder = b.place::<String>(FOLDER);
        b.serializable(tray);
        b.serializable(folder);
        b.port(tray);
        b.transition(
            SORT,
            (TakeArc::new(tray).named("memo"),),
            (folder.named("memo").passing_on("memo"),),
            |memo: Lent<String>| (memo.pass_on(),),
        );
        b.build()
    }

    /// The cabinet's template, under its name, which builds the subnet and
    /// stamps it.
    pub fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register(TEMPLATE, cabinet);
        templates
    }

    /// The net as loaded: [`INBOX`], holding `"Memo"`, and
    /// [`CABINET`], a subnet place holding a cabinet;
    /// [`FILE_IT`] takes the memo from the inbox into the cabinet's
    /// [`TRAY`]. The inbox is the net's port, where a transcript `inject`s
    /// a note.
    pub fn odd_names(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let templates = templates();
        let the_cabinet = templates
            .build(TEMPLATE, &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))?;
        let mut b = NetBuilder::new();
        let inbox = b.place::<String>(INBOX);
        let cabinet_place = b.subnet_place(CABINET, the_cabinet);
        b.serializable(inbox);
        b.port(inbox);
        let tray = b.port_of::<String>(cabinet_place, TRAY);
        b.seed(inbox, ["Memo".to_owned()]);
        b.transition(
            FILE_IT,
            (TakeArc::new(inbox).named("memo"),),
            (tray.named("memo").passing_on("memo"),),
            |memo: Lent<String>| (memo.pass_on(),),
        );
        Ok(b.build()?)
    }
}

/// The `odd-names` entry, named and described as its Python twin is.
fn odd_names_entry() -> NetEntry {
    NetEntry::new("odd-names", odd_names::odd_names)
        .description("Every name holds a slash, a hash, a space and a double quote")
        .hosting(Hosting::Manual)
}

/// The `odd-names` net alone, for the transcripts over it (PROTOCOL.md
/// §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn odd_names_registry() -> Vec<NetEntry> {
    vec![odd_names_entry()]
}

/// The protocol's conformance net `couriers` (PROTOCOL.md §11, §13.5):
/// orders loaded onto the courier each names, and calls that send the
/// courier they name out, so that a transcript shows `same_key`, the guard
/// that pairs two arcs by a key of each, on arcs that take, an order with
/// no courier there passed over, and a failed firing
/// putting both tokens back. Its names, places, keys, transitions and seed
/// match its Python twin's, `tests/protocol_nets/couriers.py`.
pub mod couriers {
    use std::fmt;

    use petritype::{Guard, Lent, Net, NetBuilder, PassOn, TakeArc};
    use petritype_runner::LoadError;
    use serde::{Deserialize, Serialize};

    /// A courier, and how many parcels it carries.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Courier {
        pub name: String,
        pub parcels: i64,
    }

    /// An order for an item, naming the courier it is for.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Order {
        pub item: String,
        pub courier: String,
    }

    /// A call for the courier it names.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Call {
        pub courier: String,
    }

    /// Why `Dispatch` failed: the courier it called carries nothing.
    #[derive(Debug)]
    pub struct NothingToCarry(pub String);

    impl fmt::Display for NothingToCarry {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{} has nothing to carry", self.0)
        }
    }

    impl std::error::Error for NothingToCarry {}

    fn courier(name: &str) -> Courier {
        Courier {
            name: name.to_owned(),
            parcels: 0,
        }
    }

    fn order(item: &str, courier: &str) -> Order {
        Order {
            item: item.to_owned(),
            courier: courier.to_owned(),
        }
    }

    /// The courier whose name is the courier key of the order or the call
    /// taken by the arc named `arc`.
    fn named_by(arc: &str) -> Guard {
        Guard::same_key((arc, "courier"), ("courier", "name"))
    }

    /// The net as loaded: `Couriers` (keyed by `name`) holding Ada,
    /// Ben and Dot, none carrying anything; `Orders` (keyed by `courier`)
    /// holding a lamp for Cleo, a book for Ben and a kite for Ada; `Calls`
    /// (keyed by `courier`), `Loaded` and `On Road` empty. `Load` takes an
    /// order and hands its transition function the courier it names, which
    /// carries one parcel more, the order going on to `Loaded`; `Dispatch`
    /// takes a call and the courier it names, which goes on the road, or
    /// fails the firing when it carries nothing, its inputs back where they
    /// were. `Couriers` and `Calls` are its ports, where a transcript
    /// `inject`s a courier and the calls.
    pub fn couriers(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let mut b = NetBuilder::new();
        let couriers = b.place::<Courier>("Couriers");
        let orders = b.place::<Order>("Orders");
        let calls = b.place::<Call>("Calls");
        let loaded = b.place::<Order>("Loaded");
        let on_road = b.place::<Courier>("On Road");
        b.serializable(couriers);
        b.serializable(orders);
        b.serializable(calls);
        b.serializable(loaded);
        b.serializable(on_road);
        b.port(couriers);
        b.port(calls);
        b.key(couriers, "name", |c: &Courier| c.name.clone());
        b.key(orders, "courier", |o: &Order| o.courier.clone());
        b.key(calls, "courier", |c: &Call| c.courier.clone());
        b.seed(couriers, [courier("Ada"), courier("Ben"), courier("Dot")]);
        b.seed(
            orders,
            [
                order("Lamp", "Cleo"),
                order("Book", "Ben"),
                order("Kite", "Ada"),
            ],
        );
        b.transition(
            "Load",
            (
                TakeArc::new(orders).named("order"),
                TakeArc::new(couriers).named("courier"),
            ),
            (
                loaded.named("order").passing_on("order"),
                couriers.named("courier"),
            ),
            |order: Lent<Order>, courier: Lent<Courier>| {
                let loaded = Courier {
                    parcels: courier.parcels + 1,
                    ..(*courier).clone()
                };
                (order.pass_on(), loaded)
            },
        )
        .guard(named_by("order"));
        b.transition(
            "Dispatch",
            (
                TakeArc::new(calls).named("call"),
                TakeArc::new(couriers).named("courier"),
            ),
            (on_road.named("courier").passing_on("courier"),),
            |_: Lent<Call>, courier: Lent<Courier>| -> Result<(PassOn<Courier>,), NothingToCarry> {
                if courier.parcels == 0 {
                    Err(NothingToCarry(courier.name.clone()))
                } else {
                    Ok((courier.pass_on(),))
                }
            },
        )
        .guard(named_by("call"));
        Ok(b.build()?)
    }
}

/// The protocol's conformance net `roll-call` (PROTOCOL.md §11, §5.1,
/// §5.2): a roll call that reads the squads in the barracks, tokens that
/// are each a net, without taking or copying them, through a survey arc, a
/// read arc and a read arc paired with another input by `same_key`, so that
/// a transcript shows them on the wire, firings that name no squad, and the
/// squads' ids and their nets' ids unchanged. `Check the Front` has an
/// auto-concurrency of 2, so two checks waiting give it an enabling degree
/// of 2, and is inline, so that a `step` that launches both lands them
/// within the request, in an order no thread can change. `Dismiss` takes a squad and waits while a call is pending, an
/// inhibitor arc on `Calls`: so the launch of `Call the Roll`, which takes
/// the last call and reads every squad, enables it waiting for a free
/// token. Its priority, 1, is above the readers' 0: while it is firable,
/// waiting or not, the readers are not, and once the roll has landed it is
/// dismissed before any check. `Muster` takes a muster order, its priority
/// its function's answer for the order: 2 for a parade, 0 for a drill, and
/// for any other order not a number, so that its priority function fails
/// and its state says so. Its names, places, key, template, transitions,
/// roll lines and seed match its Python twin's,
/// `tests/protocol_nets/roll_call.py`.
pub mod roll_call {
    use petritype::{
        Guard, InhibitorArc, Lent, Net, NetBuilder, Params, Priority, ReadArc, SurveyArc, TakeArc,
        Templates,
    };
    use petritype_runner::LoadError;
    use serde::{Deserialize, Serialize};

    /// An inspection of the squad a leader leads.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Inspection {
        pub leader: String,
    }

    /// The template `Squad`: one place, `Members`, of strings and
    /// serializable, holding the names of the template parameter `members`
    /// in order (no one without it, as a saved squad is rebuilt before its
    /// marking is loaded), and no transition. No net parameters, so nothing
    /// of `members` goes on the wire.
    ///
    /// A squad starts with its members because it cannot be filled from
    /// outside: it is encapsulated, as every net not declared exposed is.
    fn squad(params: &Params) -> Result<Net, petritype::BuildError> {
        let names = params
            .get("members")
            .and_then(serde_json::Value::as_array)
            .map(|names| {
                names
                    .iter()
                    .filter_map(|name| name.as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut b = NetBuilder::new();
        let members = b.place::<String>("Members");
        b.serializable(members);
        b.seed(members, names);
        b.build()
    }

    /// `Squad`, under its name, which builds a squad's net and stamps it.
    pub fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Squad", squad);
        templates
    }

    /// The names in a squad's `Members`, front first.
    fn members(squad: &Net) -> Vec<String> {
        let Some(place) = squad.place_named("Members") else {
            return Vec::new();
        };
        squad
            .tokens(place)
            .filter_map(|(id, _)| squad.token::<String>(place, id).cloned())
            .collect()
    }

    /// A squad as a roll line writes it: its leader, the first name in its
    /// `Members` (`""` for none), and its size, `Ada 2`.
    fn line(squad: &Net) -> String {
        let members = members(squad);
        let leader = members.first().map_or("", String::as_str);
        format!("{leader} {}", members.len())
    }

    /// A squad of these members, built from the template with them.
    fn squad_of(templates: &Templates, names: &[&str]) -> Result<Net, LoadError> {
        let mut params = Params::new();
        params.insert("members".into(), serde_json::json!(names));
        templates
            .build("Squad", &params)
            .map_err(|error| LoadError::Other(error.to_string()))
    }

    /// The net as loaded: `Barracks`, a place of nets keyed by
    /// `leader`, holding a squad of Ada and Ben and a squad of Cy; `Calls`,
    /// `Checks`, `Inspections` (keyed by `leader`), `Dismissals` and
    /// `Roll` and `Musters`, empty, all but `Roll` its ports, where a
    /// transcript `inject`s requests. `Call the Roll` reads every squad,
    /// `Check the Front` the front one, up to two at once, `Inspect` the one
    /// an inspection names, and `Dismiss` takes the oldest, at priority 1
    /// and only while `Calls` is empty (its inhibitor arc `pending`, declared
    /// last), each taking its request and writing one roll line; `Muster`,
    /// declared last, writes one for a muster order, at the priority `rank`
    /// gives the order.
    pub fn roll_call(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let templates = templates();
        let squads = [
            squad_of(&templates, &["Ada", "Ben"])?,
            squad_of(&templates, &["Cy"])?,
        ];
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let barracks = b.place_nested::<Net>("Barracks");
        let calls = b.place::<String>("Calls");
        let checks = b.place::<String>("Checks");
        let inspections = b.place::<Inspection>("Inspections");
        let dismissals = b.place::<String>("Dismissals");
        let roll = b.place::<String>("Roll");
        let musters = b.place::<String>("Musters");
        b.serializable(barracks);
        b.serializable(calls);
        b.serializable(checks);
        b.serializable(inspections);
        b.serializable(dismissals);
        b.serializable(roll);
        b.serializable(musters);
        b.port(calls);
        b.port(checks);
        b.port(inspections);
        b.port(dismissals);
        b.port(musters);
        b.key(barracks, "leader", |squad: &Net| {
            members(squad).first().cloned().unwrap_or_default()
        });
        b.key(inspections, "leader", |inspection: &Inspection| {
            inspection.leader.clone()
        });
        b.seed(barracks, squads);
        b.transition(
            "Call the Roll",
            (
                TakeArc::new(calls).named("caller"),
                SurveyArc::new(barracks).named("squads"),
            ),
            (roll.named("entry"),),
            |caller: Lent<String>, squads: Vec<&Net>| {
                let lines: Vec<String> = squads.iter().map(|squad| line(squad)).collect();
                if lines.is_empty() {
                    (format!("{caller}: nobody"),)
                } else {
                    (format!("{caller}: {}", lines.join(", ")),)
                }
            },
        );
        b.transition(
            "Check the Front",
            (
                TakeArc::new(checks).named("checker"),
                ReadArc::new(barracks).named("squad"),
            ),
            (roll.named("entry"),),
            |checker: Lent<String>, squad: &Net| (format!("{checker}: {}", line(squad)),),
        )
        .auto_concurrency(2)
        .inline();
        b.transition(
            "Inspect",
            (
                TakeArc::new(inspections).named("inspection"),
                ReadArc::new(barracks).named("squad"),
            ),
            (roll.named("entry"),),
            |_: Lent<Inspection>, squad: &Net| (format!("Inspected {}", line(squad)),),
        )
        .guard(Guard::same_key(
            ("inspection", "leader"),
            ("squad", "leader"),
        ));
        b.transition(
            "Dismiss",
            (
                TakeArc::new(dismissals).named("order"),
                TakeArc::new(barracks).named("squad"),
            ),
            (roll.named("entry"),),
            |order: Lent<String>, squad: Lent<Net>| {
                (format!("{order}: dismissed {}", line(&squad)),)
            },
        )
        .inhibitor(InhibitorArc::new(calls).named("pending"))
        .priority(1.0);
        b.transition(
            "Muster",
            (TakeArc::new(musters).named("order"),),
            (roll.named("entry"),),
            |order: Lent<String>| (format!("muster: {}", *order),),
        )
        // A muster's priority: 2 for a parade, 0 for a drill, and not a
        // number for any other order, which no rank is known for.
        .priority(Priority::function(
            "rank",
            ("order",),
            |order: &String| match order.as_str() {
                "parade" => 2.0,
                "drill" => 0.0,
                _ => f64::NAN,
            },
        ));
        Ok(b.build()?)
    }
}

/// The protocol's conformance net `trays` (PROTOCOL.md §11, §5.1, §12): a
/// unit, a token that is a net with two ports, handed an order through one
/// and its shots collected from the other by the net around it, each outer
/// arc naming the port it reaches with what its transition function puts
/// and removes there; and room in a carried net, since a unit's `Orders In`
/// holds one order at most: `Hand Over` reserves room there and is held
/// back while it is full, while `Change Order`, which removes the order
/// there as it moves the new one in, swaps it in a full place and passes
/// over a unit with no order to remove. Its names, places, limits,
/// template, transitions, guard, shot and seed match its Python twin's,
/// `tests/protocol_nets/trays.py`.
pub mod trays {
    use petritype::{
        Guard, Lent, Net, NetBuilder, NetError, Params, PassOn, Reach, TakeArc, Templates,
    };
    use petritype_runner::LoadError;

    /// The template `Unit`: `Orders In`, of capacity 1, and `Shots Out`,
    /// both of strings, serializable and empty, both ports; `Fire` takes the
    /// front order and produces `"Shot: <order>"`. No parameters.
    fn unit(_: &Params) -> Result<Net, petritype::BuildError> {
        let mut b = NetBuilder::new();
        let orders_in = b.place::<String>("Orders In");
        let shots_out = b.place::<String>("Shots Out");
        b.serializable(orders_in);
        b.serializable(shots_out);
        b.port(orders_in);
        b.port(shots_out);
        b.capacity(orders_in, 1);
        b.transition(
            "Fire",
            (TakeArc::new(orders_in).named("order"),),
            (shots_out.named("shot"),),
            |order: Lent<String>| (format!("Shot: {order}"),),
        );
        b.build()
    }

    /// `Unit`, under its name, which builds a unit's net and stamps it.
    pub fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Unit", unit);
        templates
    }

    /// Whether the unit's `Shots Out` holds a shot: `Collect`'s guard.
    fn a_shot_is_waiting(unit: &Net) -> bool {
        unit.place_named("Shots Out")
            .is_some_and(|tray| unit.count(tray) > 0)
    }

    /// The net as loaded: `Orders`, `Reports` and `Changes` empty, and
    /// `Field`, a place of nets holding one unit, empty. `Hand
    /// Over` takes an order and puts it into the front unit's `Orders In`;
    /// `Collect` takes every shot out of a unit's `Shots Out` into
    /// `Reports`, the first unit its guard accepts, one with a shot
    /// waiting; `Change Order` takes a change and a unit, removes the order
    /// in the unit's `Orders In` and moves the change in. `Orders`, holding
    /// one order at most, and `Changes` are the net's ports, where a
    /// transcript `inject`s the orders.
    pub fn trays(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let templates = templates();
        let the_unit = templates
            .build("Unit", &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))?;
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let orders = b.place::<String>("Orders");
        let field = b.place_nested::<Net>("Field");
        let reports = b.place::<String>("Reports");
        let changes = b.place::<String>("Changes");
        b.serializable(orders);
        b.serializable(field);
        b.serializable(reports);
        b.serializable(changes);
        b.port(orders);
        b.port(changes);
        b.capacity(orders, 1);
        b.seed(field, [the_unit]);
        b.transition(
            "Hand Over",
            (
                TakeArc::new(orders).named("order"),
                TakeArc::new(field)
                    .reaching([Reach::new("Orders In").passing_on("order")])
                    .named("unit"),
            ),
            (field.named("unit").passing_on("unit"),),
            |order: Lent<String>, unit: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                if let Some(tray) = unit.place_ref::<String>("Orders In") {
                    unit.net().put_lent(tray, order)?;
                }
                Ok((unit.pass_on(),))
            },
        );
        b.transition(
            "Collect",
            // The transition function removes every shot, at least the one
            // the guard waits for, and puts none back there.
            (TakeArc::new(field)
                .reaching([Reach::new("Shots Out").removes_at_least(1)])
                .named("unit"),),
            (
                reports.named("shots").at_least(1).at_most_any(),
                field.named("unit").passing_on("unit"),
            ),
            |unit: Lent<Net>| -> Result<(Vec<String>, PassOn<Net>), NetError> {
                let mut shots = Vec::new();
                if let Some(tray) = unit.place_ref::<String>("Shots Out") {
                    let held: Vec<petritype::TokenId> =
                        unit.tokens(tray.id()).map(|(id, _)| id).collect();
                    let net = unit.net();
                    for id in held {
                        shots.push(net.remove(tray, id)?.clone());
                    }
                }
                Ok((shots, unit.pass_on()))
            },
        )
        .guard(Guard::function(
            "a_shot_is_waiting",
            ("unit",),
            a_shot_is_waiting,
        ));
        b.transition(
            "Change Order",
            (
                TakeArc::new(changes).named("change"),
                // The transition function removes the order there and moves
                // the change in: no room is needed, so a full tray is
                // swapped.
                TakeArc::new(field)
                    .reaching([Reach::new("Orders In").passing_on("change").removes(1)])
                    .named("unit"),
            ),
            (field.named("unit").passing_on("unit"),),
            |change: Lent<String>, unit: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                if let Some(tray) = unit.place_ref::<String>("Orders In") {
                    let net = unit.net();
                    if let Some((order, _)) = unit.tokens(tray.id()).next() {
                        net.remove(tray, order)?;
                    }
                    net.put_lent(tray, change)?;
                }
                Ok((unit.pass_on(),))
            },
        );
        Ok(b.build()?)
    }
}

/// The protocol's conformance net `post-office` (PROTOCOL.md §11, §12,
/// DESIGN §6.9): posts, tokens that are each a net, one encapsulated, as every
/// net not declared exposed is, and one the same but declared exposed, so that a
/// transcript shows a transition function's write at a port landing, an
/// `inject` by path landing at a port, refused at a private place of the
/// encapsulated post, and landing there in the exposed one, and last a
/// function's write into a private place failing its firing. Its names,
/// places, templates, transitions and seed match its Python twin's,
/// `tests/protocol_nets/post_office.py`.
///
/// The refused `Forge` puts back the forgery and the post it took, the post
/// with its net as it was: what a function writes into a net lands with its
/// firing.
pub mod post_office {
    use petritype::{Lent, Net, NetBuilder, NetError, Params, PassOn, Reach, TakeArc, Templates};
    use petritype_runner::LoadError;
    use serde::{Deserialize, Serialize};

    /// A parcel, by its weight in grams.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Parcel {
        pub weight: i64,
    }

    /// A packet, by its weight in grams: the same field as a parcel's.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Packet {
        pub weight: i64,
    }

    /// What stands on a post's `Shelf`: the name of the variant in a token's
    /// JSON is all that says which it is.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub enum Shelved {
        Parcel(Parcel),
        Packet(Packet),
    }

    /// A post: `Inbox` and `Ledger`, both of strings, and `Shelf`, of parcels
    /// and packets, serializable and empty, `Inbox` and `Shelf` ports, and no
    /// transitions; declared exposed when `exposed` is.
    fn post(exposed: bool) -> Result<Net, petritype::BuildError> {
        let mut b = NetBuilder::new();
        let inbox = b.place::<String>("Inbox");
        let ledger = b.place::<String>("Ledger");
        let shelf = b.place::<Shelved>("Shelf");
        b.serializable(inbox);
        b.serializable(ledger);
        b.serializable(shelf);
        b.port(inbox);
        b.port(shelf);
        if exposed {
            b.exposed();
        }
        b.build()
    }

    /// `Post`, encapsulated as every net not declared exposed is, and `Exposed Post`,
    /// the same declared exposed, each under its name. No parameters.
    pub fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("Post", |_: &Params| post(false));
        templates.register("Exposed Post", |_: &Params| post(true));
        templates
    }

    /// The net as loaded: `Letters` holding `"Dear Ada"`,
    /// `Forgeries` holding `"IOU"`, and `Posts`, a place of nets, inner
    /// first, holding a `Post` and then an `Exposed Post`, both empty. The net
    /// is declared exposed, so that each post is judged by its own rule: an
    /// encapsulated net shields the nets inside it from the program and the
    /// runner (PROTOCOL.md §6.4). `Deliver` takes a letter and puts
    /// it into the front post's `Inbox`, the port its arc reaches; `Forge`
    /// takes a forgery and the front post, writes the forgery into the
    /// post's `Ledger` and passes the post on to `Posts`, and the
    /// encapsulated post refuses the write, failing the firing. `Audit`
    /// takes the front post and passes it on, keeping its id and its
    /// position, and waits for its launch, so that a reservation holds a
    /// net.
    pub fn post_office(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let templates = templates();
        let build = |name: &str| {
            templates
                .build(name, &Params::new())
                .map_err(|error| LoadError::Other(error.to_string()))
        };
        let posts_seed = [build("Post")?, build("Exposed Post")?];
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let letters = b.place::<String>("Letters");
        let forgeries = b.place::<String>("Forgeries");
        let posts = b.place_nested::<Net>("Posts");
        b.serializable(letters);
        b.serializable(forgeries);
        b.serializable(posts);
        b.seed(letters, ["Dear Ada".to_owned()]);
        b.seed(forgeries, ["IOU".to_owned()]);
        b.seed(posts, posts_seed);
        b.exposed();
        b.transition(
            "Deliver",
            (
                TakeArc::new(letters).named("letter"),
                TakeArc::new(posts)
                    .reaching([Reach::new("Inbox").passing_on("letter")])
                    .named("post"),
            ),
            (posts.named("post").passing_on("post"),),
            |letter: Lent<String>, post: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                if let Some(inbox) = post.place_ref::<String>("Inbox") {
                    post.net().put_lent(inbox, letter)?;
                }
                Ok((post.pass_on(),))
            },
        );
        b.transition(
            "Forge",
            (
                TakeArc::new(forgeries).named("forgery"),
                TakeArc::new(posts).reaching(["Ledger"]).named("post"),
            ),
            (posts.named("post").passing_on("post"),),
            |forgery: Lent<String>, post: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                if let Some(ledger) = post.place_ref::<String>("Ledger") {
                    post.net().put(ledger, (*forgery).clone())?;
                }
                Ok((post.pass_on(),))
            },
        );
        b.transition(
            "Audit",
            (TakeArc::new(posts).named("post"),),
            (posts.named("post").passing_on("post"),),
            |post: Lent<Net>| (post.pass_on(),),
        )
        .waits_for_launch();
        Ok(b.build()?)
    }
}

/// The protocol's conformance net `ballroom` (PROTOCOL.md §11, §5.1):
/// `Dance` takes a lady and a gentleman from one floor through two keyed
/// arcs, the lady's first, and `Form a Set` takes two couples from one
/// place through two plain take arcs, so that a transcript shows a
/// topology's arcs in the order §5.1 states, each transition's consuming
/// arcs in the order its firings name their tokens. Its names,
/// places, key, transitions and seed match its Python twin's,
/// `tests/protocol_nets/ballroom.py`.
pub mod ballroom {
    use std::fmt;

    use petritype::{Filter, Lent, Net, NetBuilder, TakeArc};
    use petritype_runner::LoadError;
    use serde::{Deserialize, Serialize};

    /// A dancer, and whether a lady or a gentleman.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Dancer {
        pub name: String,
        pub role: String,
    }

    /// Why `Dance` failed: the gentleman cannot dance.
    #[derive(Debug)]
    pub struct TwoLeftFeet(pub String);

    impl fmt::Display for TwoLeftFeet {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.0)
        }
    }

    impl std::error::Error for TwoLeftFeet {}

    fn role(name: &str) -> Filter {
        Filter::equal("role", name)
    }

    /// The net as loaded: `Floor` (keyed by `role`) holding Ben, Ada,
    /// Dan, Cleo, Eve and Fred, a gentleman in front; `Couples` and `Sets`
    /// empty. `Form a Set`, declared first so that a set forms as soon as
    /// two couples stand, takes two couples; `Dance` takes a lady and then
    /// a gentleman and fails for Fred, who goes back where he stood.
    pub fn ballroom(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let mut b = NetBuilder::new();
        let floor = b.place::<Dancer>("Floor");
        let couples = b.place::<String>("Couples");
        let sets = b.place::<String>("Sets");
        b.serializable(floor);
        b.serializable(couples);
        b.serializable(sets);
        b.key(floor, "role", |d: &Dancer| d.role.clone());
        b.seed(
            floor,
            [
                ("Ben", "gentleman"),
                ("Ada", "lady"),
                ("Dan", "gentleman"),
                ("Cleo", "lady"),
                ("Eve", "lady"),
                ("Fred", "gentleman"),
            ]
            .map(|(name, role)| Dancer {
                name: name.to_owned(),
                role: role.to_owned(),
            }),
        );
        b.transition(
            "Form a Set",
            (
                TakeArc::new(couples).named("first"),
                TakeArc::new(couples).named("second"),
            ),
            (sets.named("set"),),
            |first: Lent<String>, second: Lent<String>| (format!("{first} with {second}"),),
        );
        b.transition(
            "Dance",
            (
                TakeArc::new(floor).filter(role("lady")).named("lady"),
                TakeArc::new(floor)
                    .filter(role("gentleman"))
                    .named("gentleman"),
            ),
            (couples.named("couple"),),
            |lady: Lent<Dancer>, gentleman: Lent<Dancer>| -> Result<(String,), TwoLeftFeet> {
                if gentleman.name == "Fred" {
                    return Err(TwoLeftFeet(format!(
                        "{} treads on {}'s toes",
                        gentleman.name, lady.name
                    )));
                }
                Ok((format!("{} and {}", lady.name, gentleman.name),))
            },
        );
        Ok(b.build()?)
    }
}

/// The `kitchen` conformance net of PROTOCOL.md §11: inhibitor arcs,
/// weights and leasts, and arcs of one transition sharing a place, so that
/// the transcripts show each of them change whether its transition is
/// enabled and what a firing takes, reads and puts. The Python twin is
/// `tests/protocol_nets/kitchen.py`.
pub mod kitchen {
    use std::fmt;

    use petritype::{
        Filter, Guard, InhibitorArc, Lent, Net, NetBuilder, Offered, PassOn, Placement,
        PlacementFunction, ReadArc, ResetArc, Selector, SurveyArc, TakeArc, TransitionId,
    };
    use petritype_runner::LoadError;
    use serde::{Deserialize, Serialize};

    /// The kitchen's selector: `Serve Urgent` when it is offered, else the
    /// first offered.
    pub fn prefer_urgent(offered: &[Offered<'_>]) -> Option<TransitionId> {
        offered
            .iter()
            .find(|o| o.name == "Serve Urgent")
            .or_else(|| offered.first())
            .map(|o| o.transition)
    }

    /// An order for a dish, `"urgent"` or `"routine"`.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Order {
        pub dish: String,
        pub priority: String,
    }

    /// A scrap of something, of a kind: `"food"` or anything else.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Scrap {
        pub name: String,
        pub kind: String,
    }

    /// Something in the fridge, dairy or not, fresh or spoiled.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Item {
        pub name: String,
        pub dairy: bool,
        pub fresh: bool,
    }

    /// A cook of the brigade, at a station.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Cook {
        pub name: String,
        pub station: String,
    }

    /// Why `Sort Fridge` failed: the bin holds two items, and these are more.
    #[derive(Debug)]
    pub struct BinFull(pub String);

    impl fmt::Display for BinFull {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "the bin holds two items, not {}", self.0)
        }
    }

    impl std::error::Error for BinFull {}

    /// A dish `Line Up` passes on, beside its name, which its placement
    /// function reads: a `PassOn` holds nothing of its token.
    type Dish = (String, PassOn<String>);

    /// The items' names, oldest first, `"a, b, c"`, or `"nothing"`.
    fn listed<'a>(items: impl IntoIterator<Item = &'a Item>) -> String {
        let names: Vec<&str> = items.into_iter().map(|item| item.name.as_str()).collect();
        if names.is_empty() {
            "nothing".to_owned()
        } else {
            names.join(", ")
        }
    }

    fn priority(name: &str) -> Filter {
        Filter::equal("priority", name)
    }

    fn order(dish: &str, priority: &str) -> Order {
        Order {
            dish: dish.to_owned(),
            priority: priority.to_owned(),
        }
    }

    /// The net as loaded. `Cook` takes three eggs, reads two recipes
    /// and is held back by a sign in `Closed`, which `Open` takes down.
    /// `Serve Routine` takes a routine order while fewer than two urgent
    /// orders wait in the same place, and `Serve Urgent` takes an urgent
    /// one. `Clear Crates` takes every crate once two stand, `Compost`
    /// every scrap that is food once there is one, and `Brief Staff` takes
    /// a notice and reads every member of staff once there is one. Each of
    /// these transition functions writes one line into `Log`. The kitchen's
    /// selector, [`prefer_urgent`], serves an urgent order whenever that is
    /// one of the things it could do, and otherwise does the first
    /// declared.
    ///
    /// The transitions declared after them show arcs of one transition
    /// sharing a place, each place empty at load. `Sort Fridge` has three
    /// arcs on `Fridge`, declared as a survey of the dairy, at least one, a
    /// reset of the spoiled food and a take of one item, the snack. The take
    /// chooses first, by the search: the oldest item that leaves the survey
    /// some dairy. Then the reset takes the spoiled food left, and the
    /// survey reads the dairy left. It fails when it would throw out more
    /// than two items, and the items go back where they stood. `Cover`
    /// takes a cook from `Brigade` and reads another of the same station
    /// there (`same_key`), three firings at most at a time. `Plate Up`
    /// passes a dish from `Hob` on into `Pass`, which holds three at most,
    /// and puts a new side of bread in after it, so it needs room for two.
    /// `Taste` takes a check from `Checks` and two plates from `Pass` and
    /// passes both back, along arcs declared in the other order, so it
    /// needs no room. `Clear Pass`, a batch of three at most, takes one
    /// plate a time and surveys the plates left, at least one. Each of these
    /// but `Plate Up` writes into `Log` too.
    ///
    /// `Line Up`, declared last, takes two soups from `Soups` and a salad
    /// from `Salads` and passes all three on into `Counter`, along two arcs,
    /// as its placement function `soup_salad_soup` places them: the first
    /// soup, the salad, then the second soup. A soup gone cold, named
    /// `cold ...`, it leaves out, which the arc that passes on the soups
    /// does not allow, so that firing fails and its dishes go back. A salad
    /// dropped, named `dropped ...`, it panics for, so that firing fails as
    /// its placement function's and its dishes go back too.
    ///
    /// Each place the transcripts write into from outside is a port.
    pub fn kitchen(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let mut b = NetBuilder::new();
        let closed = b.place::<String>("Closed");
        let eggs = b.place::<String>("Eggs");
        let recipes = b.place::<String>("Recipes");
        let orders = b.place::<Order>("Orders");
        let crates = b.place::<String>("Crates");
        let scraps = b.place::<Scrap>("Scraps");
        let notices = b.place::<String>("Notices");
        let staff = b.place::<String>("Staff");
        let log = b.place::<String>("Log");
        let fridge = b.place::<Item>("Fridge");
        let brigade = b.place::<Cook>("Brigade");
        let hob = b.place::<String>("Hob");
        let pass = b.place::<String>("Pass");
        let checks = b.place::<String>("Checks");
        let soups = b.place::<String>("Soups");
        let salads = b.place::<String>("Salads");
        let counter = b.place::<String>("Counter");
        for place in [
            closed, eggs, recipes, crates, notices, staff, log, hob, pass, checks, soups, salads,
            counter,
        ] {
            b.serializable(place);
        }
        b.serializable(orders);
        b.serializable(scraps);
        b.serializable(fridge);
        b.serializable(brigade);
        for place in [
            closed, eggs, recipes, crates, staff, hob, pass, checks, soups, salads,
        ] {
            b.port(place);
        }
        b.port(orders);
        b.port(scraps);
        b.port(fridge);
        b.port(brigade);
        b.capacity(pass, 3);
        b.key(orders, "priority", |o: &Order| o.priority.clone());
        b.key(scraps, "kind", |s: &Scrap| s.kind.clone());
        b.key(fridge, "dairy", |i: &Item| i.dairy);
        b.key(fridge, "fresh", |i: &Item| i.fresh);
        b.key(brigade, "station", |c: &Cook| c.station.clone());
        b.seed(eggs, ["egg 1".to_owned(), "egg 2".to_owned()]);
        b.seed(recipes, ["Basque".to_owned()]);
        b.seed(orders, [order("toast", "routine"), order("soup", "urgent")]);
        b.seed(crates, ["crate 1".to_owned()]);
        b.seed(
            scraps,
            [Scrap {
                name: "wrapper".to_owned(),
                kind: "plastic".to_owned(),
            }],
        );
        b.seed(notices, ["fire drill".to_owned()]);
        b.transition(
            "Open",
            (TakeArc::new(closed).named("sign"),),
            (log.named("opening"),),
            |sign: Lent<String>| (format!("{sign} sign taken down"),),
        );
        b.transition(
            "Cook",
            (
                TakeArc::new(eggs).list_of(3).named("eggs"),
                ReadArc::new(recipes).list_of(2).named("recipes"),
            ),
            (log.named("omelette"),),
            |eggs: Vec<Lent<String>>, recipes: Vec<&String>| {
                let recipes: Vec<&str> = recipes.iter().map(|r| r.as_str()).collect();
                (format!(
                    "omelette of {} by {}",
                    eggs.iter()
                        .map(|egg| egg.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    recipes.join(" and ")
                ),)
            },
        )
        .inhibitor(InhibitorArc::new(closed).named("closed"));
        b.transition(
            "Serve Routine",
            (TakeArc::new(orders)
                .filter(priority("routine"))
                .named("order"),),
            (log.named("meal"),),
            |order: Lent<Order>| (format!("{} served", order.dish),),
        )
        .inhibitor(
            InhibitorArc::new(orders)
                .count(2)
                .filter(priority("urgent"))
                .named("urgent"),
        );
        b.transition(
            "Serve Urgent",
            (TakeArc::new(orders)
                .filter(priority("urgent"))
                .named("order"),),
            (log.named("meal"),),
            |order: Lent<Order>| (format!("{} served", order.dish),),
        );
        b.transition(
            "Clear Crates",
            (ResetArc::new(crates).at_least(2).named("crates"),),
            (log.named("stack"),),
            |crates: Vec<Lent<String>>| (format!("{} crates stacked", crates.len()),),
        );
        b.transition(
            "Compost",
            (ResetArc::new(scraps)
                .at_least(1)
                .filter(Filter::equal("kind", "food"))
                .named("food"),),
            (log.named("compost"),),
            |food: Vec<Lent<Scrap>>| {
                let names: Vec<&str> = food.iter().map(|s| s.name.as_str()).collect();
                (format!("composted {}", names.join(", ")),)
            },
        );
        b.transition(
            "Brief Staff",
            (
                TakeArc::new(notices).named("notice"),
                SurveyArc::new(staff).at_least(1).named("staff"),
            ),
            (log.named("briefing"),),
            |notice: Lent<String>, staff: Vec<&String>| {
                let staff: Vec<&str> = staff.iter().map(|s| s.as_str()).collect();
                (format!("{notice} read to {}", staff.join(", ")),)
            },
        );
        b.transition(
            "Sort Fridge",
            (
                SurveyArc::new(fridge)
                    .at_least(1)
                    .filter(Filter::equal("dairy", true))
                    .named("kept"),
                ResetArc::new(fridge)
                    .filter(Filter::equal("fresh", false))
                    .named("spoiled"),
                TakeArc::new(fridge).named("snack"),
            ),
            (log.named("sorted"),),
            |kept: Vec<&Item>,
             spoiled: Vec<Lent<Item>>,
             snack: Lent<Item>|
             -> Result<(String,), BinFull> {
                let thrown = listed(spoiled.iter().map(|item| &**item));
                if spoiled.len() > 2 {
                    return Err(BinFull(thrown));
                }
                Ok((format!(
                    "ate {}, threw out {thrown}, kept {}",
                    snack.name,
                    listed(kept)
                ),))
            },
        );
        b.transition(
            "Cover",
            (
                TakeArc::new(brigade).named("cook"),
                ReadArc::new(brigade).named("partner"),
            ),
            (log.named("relief"),),
            |cook: Lent<Cook>, partner: &Cook| {
                (format!(
                    "{} covers {} at the {}",
                    partner.name, cook.name, cook.station
                ),)
            },
        )
        .guard(Guard::same_key(("cook", "station"), ("partner", "station")))
        .auto_concurrency(3);
        b.transition(
            "Plate Up",
            (TakeArc::new(hob).named("dish"),),
            (pass.named("plated").passing_on("dish"), pass.named("side")),
            |dish: Lent<String>| {
                let side = format!("bread for {}", *dish);
                (dish.pass_on(), side)
            },
        );
        b.transition(
            "Taste",
            (
                TakeArc::new(checks).named("check"),
                TakeArc::new(pass).named("first"),
                TakeArc::new(pass).named("second"),
            ),
            (
                pass.named("second_back").passing_on("second"),
                pass.named("first_back").passing_on("first"),
                log.named("note"),
            ),
            |check: Lent<String>,
             first: Lent<String>,
             second: Lent<String>|
             -> (PassOn<String>, PassOn<String>, String) {
                let note = format!("{}: {} and {} tasted", *check, *first, *second);
                (second.pass_on(), first.pass_on(), note)
            },
        );
        b.transition(
            "Clear Pass",
            (
                TakeArc::new(pass).list_of(1).named("plates"),
                SurveyArc::new(pass).at_least(1).named("left"),
            ),
            (log.named("served"),),
            |plates: Vec<Lent<String>>, left: Vec<&String>| {
                let left: Vec<&str> = left.iter().map(|plate| plate.as_str()).collect();
                let left = left.join(", ");
                let served: Vec<String> = plates
                    .iter()
                    .map(|plate| format!("{} served, {left} left", **plate))
                    .collect();
                (served,)
            },
        )
        .batch_at_most(3);
        let lined_up = (
            counter.named("soups_out").passing_on("soups"),
            counter.named("salad_out").passing_on("salad"),
        );
        let (soups_out, salad_out) = (lined_up.0.arc_ref(), lined_up.1.arc_ref());
        b.transition(
            "Line Up",
            (
                TakeArc::new(soups).list_of(2).named("soups"),
                TakeArc::new(salads).named("salad"),
            ),
            lined_up,
            (|soups: Vec<Lent<String>>, salad: Lent<String>| -> (Vec<Dish>, Dish) {
                let dish = |dish: Lent<String>| (String::clone(&dish), dish.pass_on());
                (soups.into_iter().map(dish).collect(), dish(salad))
            })
            .placement_function(
                "soup_salad_soup",
                move |(soups, salad): (Vec<Dish>, Dish)| {
                    if salad.0.starts_with("dropped") {
                        panic!("{} is on the floor", salad.0);
                    }
                    let mut soups = soups.into_iter();
                    let first = soups.next().map(|soup| (&soups_out, soup));
                    let rest = soups.map(|soup| (&soups_out, soup));
                    let mut placement = Placement::new();
                    for (arc, (name, dish)) in
                        first.into_iter().chain([(&salad_out, salad)]).chain(rest)
                    {
                        if !name.starts_with("cold") {
                            placement.push(arc, dish);
                        }
                    }
                    placement
                },
            ),
        );
        b.selector(Selector::function("prefer_urgent", (), prefer_urgent));
        Ok(b.build()?)
    }
}

/// The `depot` conformance net of PROTOCOL.md §11: filters as functions,
/// standard, a designer's and over all, a key with a fraction and a key
/// that may be absent, net parameters a filter compares with, a place's
/// capacity, and binding functions, a designer's and `even_shares`, with a
/// binding function and a guard that fail. The Python twin is
/// `tests/protocol_nets/depot.py`.
pub mod depot {
    use petritype::{
        BindingFunction, Candidates, Filter, Guard, InhibitorArc, Lent, Net, NetBuilder, Parameter,
        ReadArc, ResetArc, TakeArc, TieBreak,
    };
    use petritype_runner::LoadError;
    use serde::{Deserialize, Serialize};

    /// A parcel: its weight has a fraction, and it may have no courier yet.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Parcel {
        pub id: String,
        pub weight: f64,
        pub zone: i64,
        pub courier: Option<String>,
    }

    /// A pallet: its id, the zone it goes to and the most weight it
    /// carries.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Pallet {
        pub id: String,
        pub zone: i64,
        pub carries: f64,
    }

    /// The order that puts the heavier of two parcels first and has two of one
    /// weight equal, so that a stable sort keeps the older first. Zero has two
    /// forms, `0.0` and `-0.0`, which are one weight: adding `0.0` makes both
    /// the first.
    fn heavier_first(a: &Parcel, b: &Parcel) -> std::cmp::Ordering {
        (b.weight + 0.0).total_cmp(&(a.weight + 0.0))
    }

    /// The two heaviest parcels handed, or every one if there are fewer,
    /// ties going to the older: a filter over all the tokens.
    pub fn two_heaviest<'a>(parcels: &[&'a Parcel]) -> Vec<&'a Parcel> {
        let mut heaviest = parcels.to_vec();
        heaviest.sort_by(|a, b| heavier_first(a, b));
        heaviest.truncate(2);
        heaviest
    }

    /// Whether a parcel's zone is an even number: a designer's filter.
    pub fn even_zone(parcel: &Parcel) -> bool {
        parcel.zone % 2 == 0
    }

    /// The zone on a parcel's label. Zone 0 marks a label never read, and
    /// asking for it panics, which is how a designer's function fails.
    pub fn zone_of(parcel: &Parcel) -> i64 {
        assert!(
            parcel.zone != 0,
            "the label of parcel {} was never read",
            parcel.id
        );
        parcel.zone
    }

    /// The binding function of `pick`: of the parcels on the shelf, the
    /// heaviest two of the pallet's zone, ties going to the older, or
    /// nothing where fewer than two are of its zone. It reads every
    /// parcel's zone, so a parcel whose label was never read makes it fail.
    pub fn heaviest_pair<'a>(
        parcels: Candidates<'a, Parcel>,
        pallet: &Pallet,
    ) -> Option<(Vec<&'a Parcel>,)> {
        let mut ours: Vec<&Parcel> = parcels
            .into_iter()
            .filter(|parcel| zone_of(parcel) == pallet.zone)
            .collect();
        if ours.len() < 2 {
            return None;
        }
        ours.sort_by(|a, b| heavier_first(a, b));
        ours.truncate(2);
        Some((ours,))
    }

    /// The guard of `pick`: the parcels weigh no more together than the
    /// pallet carries.
    pub fn light_enough(parcels: &[&Parcel], pallet: &Pallet) -> bool {
        parcels.iter().map(|parcel| parcel.weight).sum::<f64>() <= pallet.carries
    }

    /// The guard of `send_back`: a returned parcel goes back to the dock
    /// once its label is read, which fails for a label never read.
    pub fn labelled(parcel: &Parcel) -> bool {
        zone_of(parcel) > 0
    }

    /// The net as loaded, with no tokens: the transcripts inject them at
    /// its ports. Parameters `limit` (20.0) and `home` (1).
    /// A parcel over the limit goes to `Heavy`; one within it to `Light`
    /// if a courier has it and to `Held` if none has; `lift` takes the two
    /// heaviest of `Heavy` to `Crane`, which holds five at most, so that
    /// `lift` leaves what it has no room for and is held back once `Crane`
    /// is full; `load_van` every parcel of `Light`
    /// for the home zone once two are there, and `load_truck` one for
    /// another zone while no rush parcel (zone 7 or 9) waits at `Dock`;
    /// `claim` takes a held parcel of an even zone. Where several stations
    /// could work, the one declared last goes first
    /// ([`TieBreak::LastDeclared`]), so that a parcel goes as far as it can
    /// before the next is weighed.
    ///
    /// The transitions declared after them show binding functions, and
    /// functions that fail, each on places empty at load. `pick`
    /// takes a pallet from `Pallets`, which the engine picks, and the two
    /// parcels of `Shelf` that [`heaviest_pair`] picks for it, and passes
    /// them on to `Picked`; its guard [`light_enough`] turns down a pair
    /// heavier than the pallet carries, and the search goes on to the next
    /// pallet. `scan` reads a parcel of `Shelf`, waits for its launch and
    /// puts nothing anywhere; meanwhile that parcel is no candidate for
    /// `pick`. `consolidate` takes a booking from `Bookings` and passes the
    /// parcels of `North Bay` and `South Bay` on to `Trailer`, which holds
    /// four, sharing its room evenly between the two bays
    /// ([`BindingFunction::even_shares`]). `send_back` passes a parcel from
    /// `Returns` back to `Dock` once its guard [`labelled`] has read its
    /// label. Zone 0 marks a label never read: `heaviest_pair` and
    /// `labelled` panic for such a parcel ([`zone_of`]).
    pub fn depot(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        depot_with(heaviest_pair, light_enough)
    }

    /// The net of [`depot`], with `choose` as `pick`'s binding function
    /// `heaviest_pair` and `weigh` as its guard `light_enough`, each asked
    /// as they are: so that a test may see what each is handed.
    pub fn depot_with<C, W>(choose: C, weigh: W) -> Result<Net, LoadError>
    where
        C: for<'a> Fn(Candidates<'a, Parcel>, &'a Pallet) -> Option<(Vec<&'a Parcel>,)>
            + Send
            + Sync
            + 'static,
        W: Fn(&[&Parcel], &Pallet) -> bool + Send + Sync + 'static,
    {
        let mut b = NetBuilder::new();
        let [dock, heavy, light, held, crane, van, truck, claimed] = [
            "Dock", "Heavy", "Light", "Held", "Crane", "Van", "Truck", "Claimed",
        ]
        .map(|name| b.place::<Parcel>(name));
        let shelf = b.place::<Parcel>("Shelf");
        let pallets = b.place::<Pallet>("Pallets");
        let [picked, north_bay, south_bay] =
            ["Picked", "North Bay", "South Bay"].map(|name| b.place::<Parcel>(name));
        let bookings = b.place::<String>("Bookings");
        let [trailer, returns] = ["Trailer", "Returns"].map(|name| b.place::<Parcel>(name));
        for place in [
            dock, heavy, light, held, crane, van, truck, claimed, shelf, picked, north_bay,
            south_bay, trailer, returns,
        ] {
            b.serializable(place);
        }
        b.serializable(pallets);
        b.serializable(bookings);
        for place in [dock, heavy, light, held] {
            b.key(place, "weight", |p: &Parcel| p.weight);
            b.key(place, "zone", |p: &Parcel| p.zone);
            b.key(place, "courier", |p: &Parcel| p.courier.clone());
        }
        for place in [dock, shelf, north_bay, south_bay, returns] {
            b.port(place);
        }
        b.port(pallets);
        b.port(bookings);
        b.capacity(crane, 5);
        b.capacity(trailer, 4);
        b.param("limit", 20.0_f64);
        b.param("home", 1_i64);
        b.tie_break(TieBreak::LastDeclared);
        let within = || Filter::at_most("weight", Parameter::named("limit"));
        b.transition(
            "weigh_heavy",
            (TakeArc::new(dock)
                .filter(Filter::greater_than("weight", Parameter::named("limit")))
                .named("parcel"),),
            (heavy.named("heavy").passing_on("parcel"),),
            |parcel: Lent<Parcel>| (parcel.pass_on(),),
        );
        b.transition(
            "weigh_light",
            (TakeArc::new(dock)
                .filter(Filter::all_of([within(), Filter::present("courier")]))
                .named("parcel"),),
            (light.named("light").passing_on("parcel"),),
            |parcel: Lent<Parcel>| (parcel.pass_on(),),
        );
        b.transition(
            "hold",
            (TakeArc::new(dock)
                .filter(Filter::all_of([within(), Filter::absent("courier")]))
                .named("parcel"),),
            (held.named("held").passing_on("parcel"),),
            |parcel: Lent<Parcel>| (parcel.pass_on(),),
        );
        b.transition(
            "lift",
            (ResetArc::new(heavy)
                .at_least(1)
                .filter_all("two_heaviest", two_heaviest)
                .named("parcels"),),
            (crane.named("lifted").passing_on("parcels"),),
            |parcels: Vec<Lent<Parcel>>| {
                (parcels.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
            },
        );
        b.transition(
            "load_van",
            (ResetArc::new(light)
                .at_least(2)
                .filter(Filter::equal("zone", Parameter::named("home")))
                .named("parcels"),),
            (van.named("loaded").passing_on("parcels"),),
            |parcels: Vec<Lent<Parcel>>| {
                (parcels.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
            },
        );
        b.transition(
            "load_truck",
            (TakeArc::new(light)
                .filter(Filter::not_equal("zone", Parameter::named("home")))
                .named("parcel"),),
            (truck.named("loaded").passing_on("parcel"),),
            |parcel: Lent<Parcel>| (parcel.pass_on(),),
        )
        .inhibitor(
            InhibitorArc::new(dock)
                .filter(Filter::one_of("zone", [7, 9]))
                .named("rush"),
        );
        b.transition(
            "claim",
            (TakeArc::new(held)
                .filter(Filter::function("even_zone", even_zone))
                .named("parcel"),),
            (claimed.named("claimed").passing_on("parcel"),),
            |parcel: Lent<Parcel>| (parcel.pass_on(),),
        );
        let pass_on_each =
            |parcels: Vec<Lent<Parcel>>| parcels.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
        b.transition(
            "pick",
            (
                TakeArc::new(shelf).list_of(2).named("parcels"),
                TakeArc::new(pallets).named("pallet"),
            ),
            (picked.named("picked").passing_on("parcels"),),
            move |parcels: Vec<Lent<Parcel>>, _pallet: Lent<Pallet>| (pass_on_each(parcels),),
        )
        .binding_function(BindingFunction::function(
            "heaviest_pair",
            ("parcels", "pallet"),
            ("parcels",),
            choose,
        ))
        .guard(Guard::function(
            "light_enough",
            ("parcels", "pallet"),
            weigh,
        ));
        b.transition(
            "scan",
            (ReadArc::new(shelf).named("parcel"),),
            (),
            |_: &Parcel| {},
        )
        .waits_for_launch();
        b.transition(
            "consolidate",
            (
                TakeArc::new(bookings).named("booking"),
                ResetArc::new(north_bay).named("north"),
                ResetArc::new(south_bay).named("south"),
            ),
            (
                trailer.named("from_north").passing_on("north"),
                trailer.named("from_south").passing_on("south"),
            ),
            move |_booking: Lent<String>, north: Vec<Lent<Parcel>>, south: Vec<Lent<Parcel>>| {
                (pass_on_each(north), pass_on_each(south))
            },
        )
        .binding_function(BindingFunction::even_shares(&[]));
        b.transition(
            "send_back",
            (TakeArc::new(returns).named("parcel"),),
            (dock.named("back").passing_on("parcel"),),
            |parcel: Lent<Parcel>| (parcel.pass_on(),),
        )
        .guard(Guard::function("labelled", ("parcel",), labelled));
        Ok(b.build()?)
    }
}

/// The `crew` conformance net of PROTOCOL.md §11: the search for a
/// binding, going back over two arcs on one place and past a designer's
/// guard that refuses its first choice. The Python twin is
/// `tests/protocol_nets/crew.py`.
pub mod crew {
    use petritype::{Filter, Guard, Lent, Net, NetBuilder, TakeArc};
    use petritype_runner::LoadError;
    use serde::{Deserialize, Serialize};

    /// A member of staff: an electrician, a supervisor, both or neither,
    /// and the site they work at.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Worker {
        pub name: String,
        pub electrician: bool,
        pub supervisor: bool,
        pub site: String,
    }

    /// A task at a site, and whether it is electrical work.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Job {
        pub task: String,
        pub site: String,
        pub electrical: bool,
    }

    /// An electrical job needs an electrician; any worker may do another.
    pub fn qualified(job: &Job, worker: &Worker) -> bool {
        worker.electrician || !job.electrical
    }

    fn worker(name: &str, electrician: bool, supervisor: bool, site: &str) -> Worker {
        Worker {
            name: name.to_owned(),
            electrician,
            supervisor,
            site: site.to_owned(),
        }
    }

    fn job(task: &str, site: &str, electrical: bool) -> Job {
        Job {
            task: task.to_owned(),
            site: site.to_owned(),
            electrical,
        }
    }

    /// The net as the Python twin seeds it, so that neither transition is
    /// enabled at load though each arc alone has a token it accepts. `Form Crew`
    /// takes two electricians, then a supervisor, from `Staff`: Ada, the
    /// oldest, is both, so the search tries the electricians' pairs in
    /// order of age until one leaves her for the supervisor's arc. `Send
    /// Worker` sends a job a worker of its site, an electrical job only an
    /// electrician: Cy, at the electrical job's site, is none, so
    /// `qualified` refuses that pair and the search goes on. `Staff` is the
    /// port where a transcript injects the workers that give each a
    /// binding.
    pub fn crew(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let mut b = NetBuilder::new();
        let staff = b.place::<Worker>("Staff");
        let jobs = b.place::<Job>("Jobs");
        let crews = b.place::<String>("Crews");
        let at_work = b.place::<String>("At Work");
        b.serializable(staff);
        b.serializable(jobs);
        b.serializable(crews);
        b.serializable(at_work);
        b.port(staff);
        b.key(staff, "electrician", |w: &Worker| w.electrician);
        b.key(staff, "supervisor", |w: &Worker| w.supervisor);
        b.key(staff, "site", |w: &Worker| w.site.clone());
        b.key(jobs, "site", |j: &Job| j.site.clone());
        b.key(jobs, "electrical", |j: &Job| j.electrical);
        b.seed(
            staff,
            [
                worker("Ada", true, true, "South"),
                worker("Bram", true, false, "South"),
                worker("Cy", false, false, "North"),
            ],
        );
        b.seed(
            jobs,
            [
                job("rewire the hall", "North", true),
                job("sweep the yard", "East", false),
            ],
        );
        b.transition(
            "Form Crew",
            (
                TakeArc::new(staff)
                    .filter(Filter::equal("electrician", true))
                    .list_of(2)
                    .named("electricians"),
                TakeArc::new(staff)
                    .filter(Filter::equal("supervisor", true))
                    .named("supervisor"),
            ),
            (crews.named("crew"),),
            |electricians: Vec<Lent<Worker>>, supervisor: Lent<Worker>| {
                (format!(
                    "{} and {} with {}",
                    electricians[0].name, electricians[1].name, supervisor.name
                ),)
            },
        );
        b.transition(
            "Send Worker",
            (
                TakeArc::new(jobs).named("job"),
                TakeArc::new(staff).named("worker"),
            ),
            (at_work.named("assignment"),),
            |job: Lent<Job>, worker: Lent<Worker>| (format!("{} to {}", worker.name, job.task),),
        )
        .guard(Guard::all_of([
            Guard::same_key(("job", "site"), ("worker", "site")),
            Guard::function("qualified", ("job", "worker"), qualified),
        ]));
        Ok(b.build()?)
    }
}

/// The `bakery` conformance net of PROTOCOL.md §11: timed transitions and
/// a net-time deadline on a clock that stands still, so that a transcript
/// shows what the wire tells of time. The Python twin is
/// `tests/protocol_nets/bakery.py`.
pub mod bakery {
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use petritype::{
        ExternalState, Guard, Lent, Net, NetBuilder, Parameter, PassOn, TakeArc, Timing,
    };
    use petritype_runner::LoadError;
    use serde::Deserialize;

    /// How long `Proof`'s transition function waits for a `Ring` before it
    /// gives up, in real time: far longer than any transcript, so that only
    /// a `Ring` lets it go there.
    pub const HELD_AT_MOST: Duration = Duration::from_secs(30);

    /// `bakery`'s load parameters, both lengths in seconds on the wire:
    /// `rising`, an hour unless given, and `proving`, five minutes.
    #[derive(Deserialize)]
    pub struct BakeryParams {
        #[serde(default = "an_hour", with = "petritype_runner::protocol::seconds")]
        rising: Duration,
        #[serde(default = "five_minutes", with = "petritype_runner::protocol::seconds")]
        proving: Duration,
    }

    fn an_hour() -> Duration {
        Duration::from_secs(3_600)
    }

    fn five_minutes() -> Duration {
        Duration::from_secs(300)
    }

    /// Why a firing of `Proof` failed: no `Ring` let it go in time.
    #[derive(Debug)]
    pub struct NoBellRang;

    impl std::fmt::Display for NoBellRang {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("no bell rang")
        }
    }

    impl std::error::Error for NoBellRang {}

    /// The permits a `Ring` puts back and a `Proof` takes, none at first:
    /// one for each build.
    #[derive(Clone, Default)]
    struct Oven(Arc<(Mutex<u32>, Condvar)>);

    impl Oven {
        /// Puts one permit back, letting a waiting `Proof` go.
        fn release(&self) {
            let (permits, bell) = &*self.0;
            *permits.lock().unwrap_or_else(PoisonError::into_inner) += 1;
            bell.notify_one();
        }

        /// Takes one permit, waiting at most `at_most` for one; whether it
        /// took one.
        fn acquire(&self, at_most: Duration) -> bool {
            let (permits, bell) = &*self.0;
            let permits = permits.lock().unwrap_or_else(PoisonError::into_inner);
            let (mut permits, _) = bell
                .wait_timeout_while(permits, at_most, |n| *n == 0)
                .unwrap_or_else(PoisonError::into_inner);
            if *permits == 0 {
                return false;
            }
            *permits -= 1;
            true
        }
    }

    /// The designer's timing of `Rest`: due `rising` after its start.
    pub fn rested(start: SystemTime, rising: &Duration) -> Option<SystemTime> {
        start.checked_add(*rising)
    }

    /// The guard of `Look`: it never gets light.
    fn dark(_token: &String) -> bool {
        false
    }

    /// The transition function of every transition but `Proof` and `Ring`.
    fn passed_on(token: Lent<'_, String>) -> (PassOn<String>,) {
        (token.pass_on(),)
    }

    /// The net as loaded, each place of strings and serializable:
    /// `Kneaded`, `Rested`, `Shaped` (`"loaf"`), `Risen`, `Starter`
    /// (`"starter"`), `Door` (`"door"`), `Tray`, `Proofed`, `Bell`, `Rung`,
    /// `Window` (`"window"`) and `Lit`. Each transition takes one token on
    /// an arc named `token` and passes it on by one of that name:
    ///
    /// - `Rest`, `Kneaded` to `Rested`, due `rising` after its start by the
    ///   designer's timing [`rested`];
    /// - `Rise`, `Shaped` to `Risen`, `after(rising)`;
    /// - `Stir`, `Starter` back to `Starter`, every 30 minutes from 06:10
    ///   UTC, at priority 1, above every other transition's 0;
    /// - `Open`, `Door` back to `Door`, daily at 07:30 at +01:00, and waits
    ///   for its launch;
    /// - `Proof`, `Tray` to `Proofed`, which must land within `proving` of
    ///   its launch on the net's clock; its transition function, on a
    ///   thread, is held open until a `Ring` lets it go, and fails after
    ///   [`HELD_AT_MOST`];
    /// - `Ring`, `Bell` to `Rung`, untimed; its transition function lets
    ///   one `Proof` go, now or when one next starts;
    /// - `Look`, `Window` to `Lit`, untimed; its guard, the designer's
    ///   `dark`, is always false and reads outside state, `the daylight`,
    ///   asked again every 12 hours.
    ///
    /// Every transition function but `Proof`'s is inline. The net is
    /// declared exposed, so that a transcript injects into any place.
    pub fn bakery(params: BakeryParams) -> Result<Net, LoadError> {
        let oven = Oven::default();
        let mut b = NetBuilder::new();
        b.param("rising", params.rising);
        b.param("proving", params.proving);
        let places = [
            "Kneaded", "Rested", "Shaped", "Risen", "Starter", "Door", "Tray", "Proofed", "Bell",
            "Rung", "Window", "Lit",
        ]
        .map(|name| b.place::<String>(name));
        for place in places {
            b.serializable(place);
        }
        let [
            kneaded,
            rested_place,
            shaped,
            risen,
            starter,
            door,
            tray,
            proofed,
            bell,
            rung,
            window,
            lit,
        ] = places;
        b.seed(shaped, ["loaf".to_owned()]);
        b.seed(starter, ["starter".to_owned()]);
        b.seed(door, ["door".to_owned()]);
        b.seed(window, ["window".to_owned()]);
        b.exposed();
        let token = |from| (TakeArc::new(from).named("token"),);
        b.transition(
            "Rest",
            token(kneaded),
            (rested_place.named("token").passing_on("token"),),
            passed_on,
        )
        .inline()
        .timing(Timing::function("rested", ("rising",), rested));
        b.transition(
            "Rise",
            token(shaped),
            (risen.named("token").passing_on("token"),),
            passed_on,
        )
        .inline()
        .timing(Timing::after(Parameter::named("rising")));
        let six_ten = UNIX_EPOCH + Duration::from_secs(1_797_055_800);
        b.transition(
            "Stir",
            token(starter),
            (starter.named("token").passing_on("token"),),
            passed_on,
        )
        .inline()
        .priority(1.0)
        .timing(Timing::every(Duration::from_secs(1_800)).anchor(six_ten));
        b.transition(
            "Open",
            token(door),
            (door.named("token").passing_on("token"),),
            passed_on,
        )
        .inline()
        .waits_for_launch()
        .timing(Timing::daily_at("07:30", "+01:00"));
        let held = oven.clone();
        b.transition(
            "Proof",
            token(tray),
            (proofed.named("token").passing_on("token"),),
            move |token: Lent<'_, String>| {
                if held.acquire(HELD_AT_MOST) {
                    Ok((token.pass_on(),))
                } else {
                    Err(NoBellRang)
                }
            },
        )
        .net_time_deadline(Timing::after(Parameter::named("proving")));
        b.transition(
            "Ring",
            token(bell),
            (rung.named("token").passing_on("token"),),
            move |token: Lent<'_, String>| {
                oven.release();
                (token.pass_on(),)
            },
        )
        .inline();
        b.transition(
            "Look",
            token(window),
            (lit.named("token").passing_on("token"),),
            passed_on,
        )
        .inline()
        .guard(Guard::function("dark", ("token",), dark))
        .reads_external_state(
            ExternalState::new()
                .what("the daylight")
                .recheck_every(Duration::from_secs(43_200)),
        );
        Ok(b.build()?)
    }
}

/// The `kiln` conformance net of PROTOCOL.md §11: a place's limits, the
/// mechanics `depot` and `trays` cannot show. A capacity filled by
/// `inject` and refused past it, room reserved by a firing that waits for
/// its launch and the second firing held back by it, a minimum that a
/// firing fills and that holds back the arcs that would take below it,
/// an arc of every token that leaves the minimum behind, a carried net
/// passed over for want of room and then held back by, a control's remove
/// and replace, a reservation that a switched-off transition does not
/// launch and that a cancel ends, and an amount left to a transition
/// function whose most is a net parameter, set between a firing's
/// reservation and its launch. The Python twin is
/// `tests/protocol_nets/kiln.py`.
pub mod kiln {
    use petritype::control::{Control, Node};
    use petritype::{
        Command, Lent, Net, NetBuilder, NetError, Parameter, Params, PassOn, Reach, ReadArc,
        ResetArc, TakeArc, Templates,
    };
    use petritype_runner::LoadError;
    use serde::{Deserialize, Serialize};

    /// A pot, by its id.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Pot {
        pub id: String,
    }

    /// A lump of clay, by its id.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Lump {
        pub id: String,
    }

    /// An inspector, by their id.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Inspector {
        pub id: String,
    }

    /// The template `crate`: one place, `Slots`, of pots, serializable,
    /// holding two at most and the pots its parameter `pots` names (a list
    /// of ids, none unless given), and no transition. Exposed, so that a
    /// transition function whose arc reaches `Slots` may put a pot there.
    fn crate_net(params: &Params) -> Result<Net, petritype::BuildError> {
        let pots: Vec<Pot> = params
            .get("pots")
            .and_then(serde_json::Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str().map(|id| Pot { id: id.to_owned() }))
                    .collect()
            })
            .unwrap_or_default();
        let mut b = NetBuilder::new();
        let slots = b.place::<Pot>("Slots");
        b.serializable(slots);
        b.capacity(slots, 2);
        b.seed(slots, pots);
        b.exposed();
        b.build()
    }

    /// `crate`, under its name, which builds a crate's net and stamps it.
    pub fn templates() -> Templates {
        let mut templates = Templates::new();
        templates.register("crate", crate_net);
        templates
    }

    /// A crate built from the template, holding these pots.
    fn a_crate(templates: &Templates, pots: &[&str]) -> Result<Net, LoadError> {
        let mut params = Params::new();
        params.insert("pots".into(), serde_json::json!(pots));
        templates
            .build("crate", &params)
            .map_err(|error| LoadError::Other(error.to_string()))
    }

    /// The net as loaded: `Greenware`, a port, holding six pots at most;
    /// `Kiln`, three; `Shelf`, which keeps two and starts empty; `Crates`,
    /// a place of nets holding two crates, the older's `Slots`
    /// holding `s1` and `s2`, the younger's empty; `Sold`; `Clay`, a port
    /// of lumps with no limits; `Wheel`, holding `"wheel"`; and
    /// `Inspectors`, a port, empty at first. `Load`
    /// takes exactly two pots into the kiln, waiting for its launch, two
    /// firings at once; `Fire` takes every pot of the kiln, at least one,
    /// to the shelf; `Pack` moves a pot from the shelf, its arc declaring a
    /// list of 1, into a crate with room; `Sell` takes every pot of the
    /// shelf it may, at least one; and `Throw`, which fires in batches of 2
    /// to 3, takes two lumps a time from `Clay`, reads the wheel, and puts
    /// a new pot a time into `Greenware`, named `pot-` and the id of that
    /// time's first lump. `Inspect`, declared last, takes an inspector,
    /// reads the oldest pot of the shelf and waits for its launch, four
    /// firings at most at a time: while they are reserved the pot they
    /// read is neither removed nor replaced. It puts nothing anywhere.
    /// `Glaze`, a quantitative place and a port, holds up to 10 litres of
    /// glaze, none at first. `Thin` and `Thin Rechecked` each take 1 litre
    /// of it, wait for their launch, and put back along `thinned` the 1.5
    /// litres their function gives, no more than the net parameter `load`,
    /// 2.0 at first: `Thin` goes by the most its firing began with, and
    /// `Thin Rechecked` by that and by the most as its firing lands.
    /// Every transition function of a pot but `Throw`'s and `Inspect`'s
    /// passes its pots on, and `Pack` its crate. The controls on `Shelf`:
    /// `break_one` removes the shelf's oldest pot, and `glaze_one` puts
    /// `-glazed` after the id of its oldest pot not glazed, the pot keeping
    /// its token; each does nothing when there is no such pot.
    /// `load_switch`, `launch_load` and `cancel_load` switch `Load`, launch
    /// and cancel its oldest reservation.
    pub fn kiln(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let templates = templates();
        let older = a_crate(&templates, &["s1", "s2"])?;
        let younger = a_crate(&templates, &[])?;
        let mut b = NetBuilder::new();
        b.templates(&templates);
        let greenware = b.place::<Pot>("Greenware");
        let kiln = b.place::<Pot>("Kiln");
        let shelf = b.place::<Pot>("Shelf");
        let crates = b.place_nested::<Net>("Crates");
        let sold = b.place::<Pot>("Sold");
        let clay = b.place::<Lump>("Clay");
        let wheel = b.place::<String>("Wheel");
        let inspectors = b.place::<Inspector>("Inspectors");
        let glaze = b.quantitative_place::<f64>("Glaze");
        for place in [greenware, kiln, shelf, sold] {
            b.serializable(place);
        }
        b.serializable(crates);
        b.serializable(clay);
        b.serializable(wheel);
        b.serializable(inspectors);
        b.port(greenware);
        b.port(clay);
        b.port(inspectors);
        b.port(glaze);
        b.seed(wheel, ["wheel".to_owned()]);
        b.capacity(greenware, 6);
        b.capacity(kiln, 3);
        b.minimum(shelf, 2);
        b.capacity(glaze, 10.0);
        b.param("load", 2.0);
        b.seed(crates, [older, younger]);
        let load = b
            .transition(
                "Load",
                (TakeArc::new(greenware).list_of(2).named("pots"),),
                (kiln.named("loaded").passing_on("pots"),),
                |pots: Vec<Lent<Pot>>| (pots.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
            )
            .waits_for_launch()
            .auto_concurrency(2)
            .id();
        b.transition(
            "Fire",
            (ResetArc::new(kiln).at_least(1).named("pots"),),
            (shelf.named("fired").passing_on("pots"),),
            |pots: Vec<Lent<Pot>>| (pots.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        );
        b.transition(
            "Pack",
            (
                TakeArc::new(shelf).list_of(1).named("pot"),
                TakeArc::new(crates)
                    .reaching([Reach::new("Slots").passing_on("pot")])
                    .named("crate"),
            ),
            (crates.named("packed").passing_on("crate"),),
            |pot: Vec<Lent<Pot>>, packed: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let pot = pot.into_iter().next().expect("a list of 1 holds one pot");
                let slots = packed
                    .place_ref::<Pot>("Slots")
                    .expect("a crate has `Slots`");
                packed.net().put_lent(slots, pot)?;
                Ok((packed.pass_on(),))
            },
        );
        b.transition(
            "Sell",
            (ResetArc::new(shelf).at_least(1).named("pots"),),
            (sold.named("sold").passing_on("pots"),),
            |pots: Vec<Lent<Pot>>| (pots.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        );
        b.transition(
            "Throw",
            (
                TakeArc::new(clay).list_of(2).named("lumps"),
                ReadArc::new(wheel).named("wheel"),
            ),
            (greenware.named("thrown"),),
            |lumps: Vec<Lent<Lump>>, _: &String| {
                let pots: Vec<Pot> = lumps
                    .chunks(2)
                    .map(|time| Pot {
                        id: format!("pot-{}", time[0].id),
                    })
                    .collect();
                (pots,)
            },
        )
        .batch_at_least(2)
        .batch_at_most(3);
        b.transition(
            "Inspect",
            (
                TakeArc::new(inspectors).named("inspector"),
                ReadArc::new(shelf).named("pot"),
            ),
            (),
            |_: Lent<Inspector>, _: &Pot| {},
        )
        .waits_for_launch()
        .auto_concurrency(4);
        let thinned = || glaze.put_by_function().at_most(Parameter::named("load"));
        b.transition("Thin", (), (thinned().named("thinned"),), || (1.5,))
            .amount_arc(glaze.take(1.0).named("glaze"))
            .waits_for_launch();
        let rechecked = thinned().recheck_limits_when_landing();
        b.transition("Thin Rechecked", (), (rechecked.named("thinned"),), || {
            (1.5,)
        })
        .amount_arc(glaze.take(1.0).named("glaze"))
        .waits_for_launch();
        // Each gives one command, which fires nothing, and a shelf at its
        // minimum refuses a remove.
        let break_one = Control::button("break_one", "Break One", move |_, net| {
            let oldest = net.tokens(shelf.id()).next();
            Ok(oldest.map(|(pot, _)| Command::remove(shelf, pot)))
        })
        .with_node(Node::Place(shelf.id()))
        .map_err(petritype::BuildError::from)?;
        let glaze_one = Control::button("glaze_one", "Glaze One", move |_, net| {
            let unglazed = net.tokens(shelf.id()).find_map(|(token, _)| {
                let pot = net.token::<Pot>(shelf.id(), token)?;
                (!pot.id.ends_with("-glazed")).then(|| (token, pot.id.clone()))
            });
            Ok(unglazed.map(|(token, id)| {
                let glazed = Pot {
                    id: format!("{id}-glazed"),
                };
                Command::replace(shelf, token, glazed)
            }))
        })
        .with_node(Node::Place(shelf.id()))
        .map_err(petritype::BuildError::from)?;
        b.control(break_one);
        b.control(glaze_one);
        b.control(Control::switch("load_switch", "Load On", load));
        b.control(Control::launch("launch_load", "Launch Load", load));
        b.control(Control::cancel("cancel_load", "Cancel Load", load));
        Ok(b.build()?)
    }
}

/// The `scrapyard` conformance net of PROTOCOL.md §11: a car, which is a net
/// that a token carries, is stripped before the yard crushes it, so that a
/// transcript shows requests answered while a transition function inside the car
/// still runs, and the key `quiescent` of the car, which `Crush` waits for. The
/// Python twin is `tests/protocol_nets/scrapyard.py`.
pub mod scrapyard {
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::Duration;

    use petritype::{Filter, Lent, Net, NetBuilder, Params, TakeArc, Templates};
    use petritype_runner::LoadError;

    /// How long `Remove radio`'s transition function waits at the gate before it
    /// gives up, in real time, so that a replay that never opens it fails and
    /// does not hang.
    pub const HELD_AT_MOST: Duration = Duration::from_secs(30);

    /// Why a firing of `Remove radio` failed: the gate stayed shut.
    #[derive(Debug)]
    pub struct NobodyOpenedTheGate;

    impl std::fmt::Display for NobodyOpenedTheGate {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("nobody opened the gate")
        }
    }

    impl std::error::Error for NobodyOpenedTheGate {}

    /// The yard's gate, shut at first and then open for good: one for each
    /// build.
    #[derive(Clone, Default)]
    struct Gate(Arc<(Mutex<bool>, Condvar)>);

    impl Gate {
        fn open(&self) {
            let (open, opened) = &*self.0;
            *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
            opened.notify_all();
        }

        /// Waits at most `at_most` for the gate to open; whether it is open.
        fn wait(&self, at_most: Duration) -> bool {
            let (open, opened) = &*self.0;
            let open = open.lock().unwrap_or_else(PoisonError::into_inner);
            let (open, _) = opened
                .wait_timeout_while(open, at_most, |open| !*open)
                .unwrap_or_else(PoisonError::into_inner);
            *open
        }
    }

    /// The template `Car`: `Radio`, holding `"radio"`, and `Oil`, a port, holding
    /// `"oil"`, both of strings and serializable. `Remove radio` takes the radio,
    /// and its transition function waits at `gate` where one is given. `Drain
    /// oil` takes the oil and waits for its launch. Both run on a thread, and
    /// neither has an output.
    fn car(gate: Option<Gate>) -> Result<Net, petritype::BuildError> {
        let mut b = NetBuilder::new();
        let radio = b.place::<String>("Radio");
        let oil = b.place::<String>("Oil");
        for (place, token) in [(radio, "radio"), (oil, "oil")] {
            b.serializable(place);
            b.seed(place, [token.to_owned()]);
        }
        b.port(oil);
        b.transition(
            "Remove radio",
            (TakeArc::new(radio).named("radio"),),
            (),
            move |_: Lent<String>| match &gate {
                Some(gate) if !gate.wait(HELD_AT_MOST) => Err(NobodyOpenedTheGate),
                _ => Ok(()),
            },
        );
        b.transition(
            "Drain oil",
            (TakeArc::new(oil).named("oil"),),
            (),
            |_: Lent<String>| {},
        )
        .waits_for_launch();
        b.build()
    }

    /// `Car`, under its name, whose car stands at `gate` where one is given.
    fn cars(gate: Option<Gate>) -> Templates {
        let mut templates = Templates::new();
        templates.register("Car", move |_: &Params| car(gate.clone()));
        templates
    }

    /// `Car`, under its name, which builds a car's net and stamps it. A car
    /// built by it stands at no gate, and its radio comes out at once.
    pub fn templates() -> Templates {
        cars(None)
    }

    /// The net as loaded: `Cars`, a place of nets, one car, and `Keys`, a port of
    /// strings, empty; both serializable. `Crush` takes a car by a filter on its
    /// key `quiescent`, and `Open the gate` takes a key and lets the function of
    /// `Remove radio` return, so that a request decides when it does and no time
    /// does. Both are inline, and neither has an output. The yard is declared
    /// exposed, so that a transcript can put more oil into the car; a car is
    /// encapsulated.
    pub fn scrapyard(_: &petritype_runner::Params) -> Result<Net, LoadError> {
        let gate = Gate::default();
        let first = cars(Some(gate.clone()))
            .build("Car", &Params::new())
            .map_err(|error| LoadError::Other(error.to_string()))?;
        let mut b = NetBuilder::new();
        b.exposed();
        b.templates(&templates());
        let cars = b.place_nested::<Net>("Cars");
        let keys = b.place::<String>("Keys");
        b.serializable(cars);
        b.serializable(keys);
        b.port(keys);
        b.seed(cars, [first]);
        let quiescent = Filter::equal("quiescent", true);
        b.transition(
            "Crush",
            (TakeArc::new(cars).filter(quiescent).named("car"),),
            (),
            |_: Lent<Net>| {},
        )
        .inline();
        b.transition(
            "Open the gate",
            (TakeArc::new(keys).named("key"),),
            (),
            move |_: Lent<String>| gate.open(),
        )
        .inline();
        Ok(b.build()?)
    }
}

/// The `scrapyard` entry, named and described as its Python twin is.
fn scrapyard_entry() -> NetEntry {
    NetEntry::new("scrapyard", scrapyard::scrapyard)
        .description("A car is stripped of its radio and its oil, and then crushed")
        .hosting(Hosting::Manual)
}

/// The `scrapyard` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn scrapyard_registry() -> Vec<NetEntry> {
    vec![scrapyard_entry()]
}

/// The `kiln` entry, named and described as its Python twin is.
fn kiln_entry() -> NetEntry {
    NetEntry::new("kiln", kiln::kiln)
        .description("Pots are loaded, fired, shelved and packed within their places' limits")
        .hosting(Hosting::Manual)
}

/// The `kiln` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn kiln_registry() -> Vec<NetEntry> {
    vec![kiln_entry()]
}

/// The `bakery` entry, named and described as its Python twin is.
fn bakery_entry() -> NetEntry {
    NetEntry::typed("bakery", bakery::bakery)
        .description(
            "Dough rests and rises, a starter is stirred, the door opens, and buns proof until the bell",
        )
        .param(ParamSpec::new("rising", "Duration").default(3_600.0))
        .param(ParamSpec::new("proving", "Duration").default(300.0))
        .hosting(Hosting::Manual)
}

/// The `bakery` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn bakery_registry() -> Vec<NetEntry> {
    vec![bakery_entry()]
}

/// The `crew` entry, named and described as its Python twin is.
fn crew_entry() -> NetEntry {
    NetEntry::new("crew", crew::crew)
        .description(
            "Two electricians and a supervisor form a crew, and a job is sent a worker of its site who can do it",
        )
        .hosting(Hosting::Manual)
}

/// The `crew` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn crew_registry() -> Vec<NetEntry> {
    vec![crew_entry()]
}

/// The `depot` entry, named and described as its Python twin is.
fn depot_entry() -> NetEntry {
    NetEntry::new("depot", depot::depot)
        .description("Parcels are weighed, held, lifted and loaded by their keys")
        .hosting(Hosting::Manual)
}

/// The `depot` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn depot_registry() -> Vec<NetEntry> {
    vec![depot_entry()]
}

/// The `kitchen` entry, named and described as its Python twin is.
fn kitchen_entry() -> NetEntry {
    NetEntry::new("kitchen", kitchen::kitchen)
        .description(
            "A kitchen waits for enough eggs, crates and staff, and for fewer urgent orders",
        )
        .hosting(Hosting::Manual)
}

/// The `kitchen` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn kitchen_registry() -> Vec<NetEntry> {
    vec![kitchen_entry()]
}

/// The `ballroom` entry, named and described as its Python twin is.
fn ballroom_entry() -> NetEntry {
    NetEntry::new("ballroom", ballroom::ballroom)
        .description(
            "A dance takes a lady and a gentleman from the floor, and two couples form a set",
        )
        .hosting(Hosting::Manual)
}

/// The `ballroom` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn ballroom_registry() -> Vec<NetEntry> {
    vec![ballroom_entry()]
}

/// The `post-office` entry, named and described as its Python twin is.
fn post_office_entry() -> NetEntry {
    NetEntry::new("post-office", post_office::post_office)
        .description(
            "Letters are delivered to a post's inbox, and a forgery written into its ledger is refused",
        )
        .hosting(Hosting::Manual)
}

/// The `post-office` net alone, for the transcripts over it (PROTOCOL.md
/// §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn post_office_registry() -> Vec<NetEntry> {
    vec![post_office_entry()]
}

/// The `trays` entry, named and described as its Python twin is.
fn trays_entry() -> NetEntry {
    NetEntry::new("trays", trays::trays)
        .description(
            "A unit is handed an order through one tray and its shots are collected from another",
        )
        .hosting(Hosting::Manual)
}

/// The `trays` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn trays_registry() -> Vec<NetEntry> {
    vec![trays_entry()]
}

/// The `roll-call` entry, named and described as its Python twin is.
fn roll_call_entry() -> NetEntry {
    NetEntry::new("roll-call", roll_call::roll_call)
        .description("A roll call reads the squads in the barracks without taking them")
        .hosting(Hosting::Manual)
}

/// The `roll-call` net alone, for the transcripts over it (PROTOCOL.md
/// §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn roll_call_registry() -> Vec<NetEntry> {
    vec![roll_call_entry()]
}

/// The `couriers` entry, named and described as its Python twin is.
fn couriers_entry() -> NetEntry {
    NetEntry::new("couriers", couriers::couriers)
        .description(
            "Orders are loaded onto the courier they name, and a call sends that courier out",
        )
        .hosting(Hosting::Manual)
}

/// The `couriers` net alone, for the transcripts over it (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn couriers_registry() -> Vec<NetEntry> {
    vec![couriers_entry()]
}

/// The `parcel-distribution` entry, named and described as its Python twin
/// is.
fn parcel_distribution_entry() -> NetEntry {
    NetEntry::new("parcel-distribution", parcel_distribution)
        .description("Sort, stage and dispatch parcels")
        .hosting(Hosting::Manual)
}

/// The `parcel-distribution` net alone, for the transcripts over it
/// (PROTOCOL.md §11).
#[allow(
    dead_code,
    reason = "for the tests, here and in the viewer; the binary carries every net by `registry`"
)]
pub fn parcel_distribution_registry() -> Vec<NetEntry> {
    vec![parcel_distribution_entry()]
}

/// Every net the example binary carries, the workshop's `Ship` told by
/// `steps` when its step has returned.
pub fn registry(steps: &executor::Steps) -> Vec<NetEntry> {
    vec![
        parcel_distribution_entry(),
        transit_entry(),
        wildlife_entry(),
        shop_entry(),
        traffic_light_entry(),
        turns_entry(),
        levels_entry(),
        groups_entry(),
        workshop_entry(workshop::factory(steps.clone())),
        cellar_entry(),
        harbour_entry(),
        odd_names_entry(),
        couriers_entry(),
        roll_call_entry(),
        trays_entry(),
        post_office_entry(),
        ballroom_entry(),
        kitchen_entry(),
        depot_entry(),
        crew_entry(),
        bakery_entry(),
        kiln_entry(),
        scrapyard_entry(),
    ]
}
