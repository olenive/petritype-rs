//! A duplicate of a net that no template built, and which net's handles a
//! duplicate takes (`rules/from-outside.md` 15): those of its family, the
//! nets that share the shape first declared in one of them, each as its own.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::control::{Control, Pressed, Value};
use petritype::{
    Clock, Command, CommandError, Counts, Event, FiringId, Lent, Nested, Net, NetBuilder, NetError,
    OutputArcRef, Params, PlaceRef, Placement, PlacementFunction, PressError, QuantityRef,
    Stepping, SubnetRef, TakeArc, Templates, TransitionId,
};

use crate::support::{Waiting, gate::Gate};

/// The handles the program keeps of a desk as it was built.
#[derive(Clone)]
struct Handles {
    inbox: PlaceRef<u32>,
    small: PlaceRef<u32>,
    large: PlaceRef<u32>,
    ink: QuantityRef<f64>,
    sort: TransitionId,
    /// The arc of `Sort` into `Small`.
    to_small: OutputArcRef<u32>,
}

/// A desk built by code: a control `clear` that empties `Inbox`, another that
/// puts a letter there, one that adds ink, and `Sort`, whose placement function
/// puts a letter below 10 in `Small` and any other in `Large`.
fn desk() -> (Net, Handles) {
    let mut b = NetBuilder::new();
    let handles = declare_desk(&mut b);
    (b.build().expect("it builds"), handles)
}

fn declare_desk(b: &mut NetBuilder) -> Handles {
    let inbox = b.place::<u32>("Inbox");
    let small = b.place::<u32>("Small");
    let large = b.place::<u32>("Large");
    for place in [inbox, small, large] {
        b.serializable(place);
    }
    let ink = b.quantitative_place::<f64>("Ink");
    b.capacity(ink, 10.0);
    b.seed_amount(ink, 2.5);
    b.seed(inbox, [3, 30]);
    b.param("heat", 1_u32);
    let (to_small, to_large) = (
        small.named("small").at_most(1),
        large.named("large").at_most(1),
    );
    let arcs = (to_small.arc_ref(), to_large.arc_ref());
    let handle = to_small.arc_ref();
    let sort = b
        .transition(
            "Sort",
            (TakeArc::new(inbox).named("letter"),),
            (to_small, to_large),
            (|letter: Lent<u32>| *letter).placement_function("by_size", move |letter: u32| {
                let arc = if letter < 10 { &arcs.0 } else { &arcs.1 };
                Placement::new().along(arc, letter)
            }),
        )
        .id();
    b.control(Control::button("clear", "Clear", move |_, _| {
        Ok(Some(Command::set_tokens(inbox, [])))
    }));
    b.control(Control::inject("add", "Add", inbox, |_, _| 7));
    b.control(Control::fire("sort", "Sort", sort));
    b.control(Control::button("fill", "Fill", move |_, net| {
        let more = net.level(ink).available;
        Ok(Some(Command::add_amount(ink, more)))
    }));
    b.exposed();
    Handles {
        inbox,
        small,
        large,
        ink,
        sort,
        to_small: handle,
    }
}

/// What `place` of `net` holds, asked with the program's own handle.
fn held(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(token, _)| *net.token::<u32>(place.id(), token).expect("a letter"))
        .collect()
}

#[test]
fn a_control_of_a_copy_acts_on_the_copy_alone() {
    let (net, at) = desk();
    let mut copy = net.duplicate().expect("a copy");
    assert_ne!(copy.id(), net.id(), "a net of its own");
    assert_eq!(copy.template(), None);

    assert_eq!(copy.press("clear", Value::None).unwrap(), Pressed::Applied);
    assert_eq!(held(&copy, at.inbox), [0_u32; 0]);
    assert_eq!(held(&net, at.inbox), [3, 30], "the original keeps its own");

    assert_eq!(copy.press("add", Value::None).unwrap(), Pressed::Applied);
    assert_eq!(copy.press("fill", Value::None).unwrap(), Pressed::Applied);
    assert_eq!(held(&copy, at.inbox), [7]);
    assert_eq!(copy.level(at.ink).available, 5.0);
    let Pressed::Fired(firing) = copy.press("sort", Value::None).unwrap() else {
        panic!("it fires");
    };
    assert!(copy.wait(&[firing]).unwrap()[0].landed());
    assert_eq!(held(&copy, at.small), [7], "by the placement function");
    assert_eq!(held(&net, at.small), [0_u32; 0]);
    assert_eq!(net.level(at.ink).available, 2.5);
}

/// Every kind of handle, of the original and of a copy, is taken by each net of
/// the family as its own.
#[test]
fn a_handle_means_the_place_of_the_net_it_is_given_to() {
    let (mut net, at) = desk();
    let mut copy = net.duplicate().expect("a copy");
    let mut again = copy.duplicate().expect("a copy of a copy");
    let of_the_last = Handles {
        inbox: again.place_ref("Inbox").expect("of letters"),
        sort: again.transition_named("Sort").expect("declared"),
        ..at.clone()
    };
    assert_eq!(of_the_last.inbox, at.inbox, "one handle for the family");
    for (n, net) in [&mut net, &mut copy, &mut again].into_iter().enumerate() {
        for at in [&at, &of_the_last] {
            let n = 100 * (n as u32 + 1);
            net.set_tokens(at.inbox, [n]);
            net.put(at.inbox, n + 1);
            net.try_put(at.inbox, n + 2).expect("its own place");
            net.try_extend(at.inbox, [n + 3]).expect("its own place");
            let first = net.tokens(at.inbox.id()).next().expect("a letter").0;
            net.replace(at.inbox, first, n + 9).expect("its own place");
            assert_eq!(net.take(at.inbox, 1), [n + 9]);
            let first = net.tokens(at.inbox.id()).next().expect("a letter").0;
            net.apply(Command::remove(at.inbox, first))
                .expect("its own place");
            net.apply(Command::put(at.inbox, n + 4)).expect("its own");
            // A command made by hand may name the net itself.
            let by_hand = Command::Extend {
                place: at.inbox.id(),
                tokens: vec![Box::new(n + 5)],
                net: Some(net.id()),
            };
            net.apply(by_hand).expect("its own");
            assert_eq!(held(net, at.inbox), [n + 2, n + 3, n + 4, n + 5]);

            net.set_amount(at.ink, f64::from(n) / 100.0)
                .expect("its own place");
            net.apply(Command::add_amount(at.ink, 0.5))
                .expect("its own place");
            assert_eq!(net.level(at.ink).available, f64::from(n) / 100.0 + 0.5);
            let copied = net.snapshot().expect("its places are cloned");
            assert_eq!(copied.level(at.ink), net.level(at.ink));

            net.switch_off(at.sort).expect("its own transition");
            assert!(!net.is_switched_on(at.sort));
            net.apply(Command::switch_on(at.sort)).expect("its own");
            let firing = net.fire(at.sort).expect("its own").expect("named");
            assert!(net.wait(&[firing]).unwrap()[0].landed());
            assert_eq!(net.tokens(at.large.id()).last().map(|_| ()), Some(()));
        }
    }
    assert_eq!(held(&net, at.large), [102, 102]);
    assert_eq!(held(&copy, at.large), [202, 202]);
    assert_eq!(held(&again, at.large), [302, 302]);
}

/// The refusals of a handle of an unrelated net, built by the same code, are the
/// same for a net and for its copy.
#[test]
fn a_handle_of_a_net_of_another_family_is_refused_by_both() {
    let (net, _) = desk();
    let copy = net.duplicate().expect("a copy");
    let (other, theirs) = desk();
    let of_a_copy = Handles {
        inbox: other.duplicate().unwrap().place_ref("Inbox").unwrap(),
        ..theirs.clone()
    };
    for mut net in [net, copy] {
        for at in [&theirs, &of_a_copy] {
            let nowhere = |refused| matches!(refused, Err(NetError::NoSuchPlace { .. }));
            assert!(nowhere(net.try_put(at.inbox, 1).map(drop)));
            assert!(nowhere(net.set_amount(at.ink, 1.0)));
            assert!(matches!(
                net.apply(Command::put(at.inbox, 1)),
                Err(CommandError::Net(NetError::NoSuchPlace { .. }))
            ));
            assert!(matches!(
                net.fire(at.sort),
                Err(NetError::UnknownTransition { .. })
            ));
        }
        let own = net.id();
        let refusal = |act: &mut dyn FnMut()| {
            let said = std::panic::catch_unwind(std::panic::AssertUnwindSafe(act));
            *said.expect_err("refused").downcast::<String>().unwrap()
        };
        let expected = |method: &str, place: u32| {
            format!(
                "{method}: this handle points at place #{place} of net #{}, but this is net \
                 #{own} (a PlaceRef only works with the net whose builder handed it out, and with \
                 its duplicates)",
                other.id()
            )
        };
        let put = refusal(&mut || {
            net.put(theirs.inbox, 1);
        });
        assert_eq!(put, expected("put", 0));
        let level = refusal(&mut || {
            net.level(theirs.ink);
        });
        assert_eq!(level, expected("level", theirs.ink.id().index()));
        assert_eq!(held(&net, net.place_ref("Inbox").unwrap()), [3, 30]);
    }
}

/// A placement function that answers with an arc of a copy places along this
/// net's own; one of another family fails its firing.
#[test]
fn an_arc_of_a_copy_is_the_arc_of_the_net_that_fires() {
    let send: Arc<Mutex<Option<OutputArcRef<u32>>>> = Arc::default();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.serializable(inbox);
    b.serializable(out);
    b.seed(inbox, [1, 2]);
    let arc = out.named("out").at_most(1);
    *send.lock().unwrap() = Some(arc.arc_ref());
    let sent = Arc::clone(&send);
    b.transition(
        "Send",
        (TakeArc::new(inbox).named("letter"),),
        (arc,),
        (|letter: Lent<u32>| *letter).placement_function("along", move |letter: u32| {
            Placement::new().along(sent.lock().unwrap().as_ref().unwrap(), letter)
        }),
    );
    let net = b.build().expect("it builds");
    let mut copy = net.duplicate().expect("a copy");
    assert!(copy.fire_choice_and_wait().expect("it fires").is_some());
    assert_eq!(held(&copy, out), [1]);

    // The desk's arc has another name and is of another family.
    *send.lock().unwrap() = Some(desk().1.to_small);
    let refused = copy.fire_choice_and_wait().expect_err("no arc of this net");
    assert!(refused.to_string().contains("small"), "{refused}");
    assert_eq!(held(&copy, inbox), [2], "back where it was");
}

/// What `from-outside.md` 15 lists.
#[test]
fn a_copy_has_what_a_save_and_a_restore_would_give() {
    let (mut net, at) = desk();
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
    net.set_clock(Clock::simulated(start)).unwrap();
    net.advance_by(Duration::from_secs(7)).unwrap();
    let told: Arc<Mutex<u32>> = Arc::default();
    let count = Arc::clone(&told);
    net.observe(move |_: &Event, _, _| *count.lock().unwrap() += 1);
    net.set_param("heat", 2_u32).unwrap();
    net.fire_choice_and_wait().unwrap();
    net.switch_off(at.sort).unwrap();
    net.set_amount(at.ink, 4.5).unwrap();
    let before = *told.lock().unwrap();
    assert!(before > 0, "the original is observed");

    let mut copy = net.duplicate().expect("a copy");
    assert_eq!(copy.to_json().unwrap(), net.to_json().unwrap());
    assert_eq!(copy.param::<u32>("heat"), Some(&2));
    assert_eq!(copy.level(at.ink).available, 4.5);
    assert!(!copy.is_switched_on(at.sort));
    let one = Counts {
        reserved: 1,
        launched: 1,
        landed: 1,
        failed: 0,
    };
    assert_eq!(copy.counts(), one);
    assert_eq!(copy.next_firing_id(), FiringId::new(2));
    assert_eq!(copy.now(), start + Duration::from_secs(7));
    assert_eq!(copy.state_counter(), 0);
    assert_eq!(copy.label_limit(), net.label_limit());
    assert_eq!(copy.is_exposed(), net.is_exposed());
    assert_eq!(copy.controls().len(), net.controls().len());

    copy.advance_by(Duration::from_secs(3)).unwrap();
    assert_eq!(net.now(), start + Duration::from_secs(7), "its own clock");
    copy.set_param("heat", 5_u32).unwrap();
    assert_eq!(net.param::<u32>("heat"), Some(&2), "and its own parameters");
    copy.put(at.inbox, 1);
    assert_eq!(*told.lock().unwrap(), before, "no observer of the original");
}

/// A firing under way in the original is not in the copy: its tokens are in
/// their places, and its number is not given again.
#[test]
fn a_firing_under_way_is_not_in_a_copy() {
    let gate = Gate::default();
    let hold = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let ink = b.quantitative_place::<i64>("Ink");
    b.serializable(inbox);
    b.seed(inbox, [1, 2, 3]);
    b.seed_amount(ink, 5);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(inbox).named("letter"),),
            (),
            move |_: Lent<u32>| hold.pass(),
        )
        .amount_arc(ink.take(2).named("ink"))
        .id();
    let keep = b
        .transition(
            "Keep",
            (TakeArc::new(inbox).named("letter"),),
            (),
            |_: Lent<u32>| {},
        )
        .waits_for_launch()
        .id();
    b.exposed();
    let mut net = b.build().expect("it builds");
    let firing = net.fire(work).unwrap().expect("named");
    net.fire(keep).unwrap().expect("reserved");
    assert_eq!(net.count(inbox.id()), 1);

    let mut copy = net.duplicate().expect("a copy");
    assert_eq!(held(&copy, inbox), [1, 2, 3], "each in its place");
    let level = copy.level(ink);
    assert_eq!(level.available, 5);
    assert!(copy.firings_in_flight().is_empty() && copy.firings_reserved().is_empty());
    assert_eq!(copy.counts(), Counts::default());
    assert_eq!(copy.next_firing_id(), FiringId::new(3));
    copy.set_amount(ink, 0).expect("no firing holds it");
    copy.set_tokens(inbox, []);

    gate.open();
    assert!(
        net.wait(&[firing]).unwrap()[0].landed(),
        "the original goes on"
    );
}

/// A token that carries a net, which says how it is copied.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Cart {
    name: String,
    desk: Net,
}

impl Nested for Cart {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("desk", &self.desk)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("desk", &mut self.desk)]
    }
    fn duplicate(&self) -> Result<Self, NetError> {
        Ok(Cart {
            name: self.name.clone(),
            desk: self.desk.duplicate()?,
        })
    }
}

/// One that does not say.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Crate {
    desk: Net,
}

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("desk", &self.desk)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("desk", &mut self.desk)]
    }
}

/// A hall with a desk in a subnet place and one in a cart, neither built by a
/// template, and the desks' own handles.
fn hall() -> Result<(NetBuilder, PlaceRef<Cart>, SubnetRef, Handles, Handles), NetError> {
    let mut b = NetBuilder::new();
    let carts = b.place_nested::<Cart>("Carts");
    b.serializable(carts);
    b.stepping(carts, Stepping::Passive);
    let (desk_in_place, in_place) = desk();
    let (desk_in_cart, in_cart) = desk();
    let office = b.subnet_place("Office", desk_in_place);
    let cart = Cart {
        name: "Ada's".to_owned(),
        desk: desk_in_cart,
    };
    b.seed(carts, [cart]);
    b.exposed();
    Ok((b, carts, office, in_place, in_cart))
}

/// Both nets inside `net`, found by its own places' names.
fn inside(net: &Net) -> [&Net; 2] {
    let carts = net.place_named("Carts").expect("declared");
    let (cart, _) = net.tokens(carts).next().expect("a cart");
    let office = net.place_named("Office").expect("declared");
    [
        net.subnet(office).expect("a subnet"),
        net.nested(carts, cart).expect("nested")[0].1,
    ]
}

/// The nets inside `net`, each put `letter` in its `Inbox` with the handle of
/// the desk it was copied from, and cleared by its own control first.
fn written(net: &mut Net, office: SubnetRef, (in_place, in_cart): (&Handles, &Handles)) {
    net.subnet_scope(office.id(), |desk| {
        assert_eq!(desk.press("clear", Value::None).unwrap(), Pressed::Applied);
        desk.put(in_place.inbox, 1);
    })
    .expect("lent");
    let carts = net.place_named("Carts").expect("declared");
    let (cart, _) = net.tokens(carts).next().expect("a cart");
    net.nested_scope(carts, cart, |nets| {
        assert_eq!(
            nets[0].1.press("clear", Value::None).unwrap(),
            Pressed::Applied
        );
        nets[0].1.put(in_cart.inbox, 2);
    })
    .expect("lent");
}

#[test]
fn a_subnet_and_a_carried_net_are_copied_with_their_net() {
    let (b, carts, office, in_place, in_cart) = hall().unwrap();
    let mut net = b.build().expect("it builds");
    let mut copy = net.duplicate().expect("a copy");
    for (own, copied) in inside(&net).into_iter().zip(inside(&copy)) {
        assert_ne!(own.id(), copied.id());
        assert_eq!(own.to_json().unwrap(), copied.to_json().unwrap());
    }
    assert_eq!(copy.stepping(carts.id()), Some(Stepping::Passive));
    let (cart, _) = copy.tokens(carts.id()).next().expect("a cart");
    assert_eq!(copy.token::<Cart>(carts.id(), cart).unwrap().name, "Ada's");

    written(&mut copy, office, (&in_place, &in_cart));
    assert_eq!(held(inside(&copy)[0], in_place.inbox), [1]);
    assert_eq!(held(inside(&copy)[1], in_cart.inbox), [2]);
    for own in inside(&net) {
        assert_eq!(held(own, in_place.inbox), [3, 30], "as it was");
    }
    // A copy of the copy, whose nets inside are copies too.
    let mut again = copy.duplicate().expect("a copy");
    written(&mut again, office, (&in_place, &in_cart));
    written(&mut net, office, (&in_place, &in_cart));
}

/// A net of a template, whose subnet and carried net no template built: its
/// template builds it again, and the nets inside are copied too.
#[test]
fn a_net_of_a_template_is_copied_with_the_nets_no_template_built() {
    let mut templates = Templates::new();
    templates.register("Hall", |_: &Params| hall().unwrap().0.build());
    let mut net = templates.build("Hall", &Params::new()).unwrap();
    let carts = net.place_ref::<Cart>("Carts").unwrap();
    let (cart, _) = net.tokens(carts.id()).next().expect("a cart");
    net.nested_scope(carts.id(), cart, |nets| {
        nets[0].1.press("clear", Value::None).unwrap();
    })
    .unwrap();
    let mut copy = net.duplicate().expect("a copy");
    for (own, copied) in inside(&net).into_iter().zip(inside(&copy)) {
        assert_ne!(own.id(), copied.id());
        assert_eq!(own.to_json().unwrap(), copied.to_json().unwrap());
        // One family: a handle of the one is the other's.
        assert_eq!(
            own.place_ref::<u32>("Inbox"),
            copied.place_ref::<u32>("Inbox")
        );
    }
    let copied = copy.tokens(carts.id()).next().expect("a cart").0;
    copy.nested_scope(carts.id(), copied, |nets| {
        assert_eq!(
            nets[0].1.press("add", Value::None).unwrap(),
            Pressed::Applied
        );
    })
    .unwrap();
    assert!(net.to_json().is_err(), "its save is refused as before");
    // The subnet the factory built, whose own functions hold its builder's
    // handles, is copied alone as well.
    let office = copy.subnet(copy.place_named("Office").unwrap()).unwrap();
    let mut alone = office.duplicate().expect("a copy");
    assert_eq!(alone.press("clear", Value::None).unwrap(), Pressed::Applied);
    let own = inside(&net)[0].place_ref::<u32>("Inbox").unwrap();
    assert_eq!(held(&alone, own), [0_u32; 0]);
}

/// What a duplicate is still refused for: every reason, in the order of the
/// places.
#[test]
fn what_cannot_be_copied_is_told_with_every_other_reason() {
    let mut b = NetBuilder::new();
    b.place::<u32>("Plain");
    let crates = b.place_nested::<Crate>("Crates");
    b.serializable(crates);
    b.seed(crates, [Crate { desk: desk().0 }]);
    let mut shed = NetBuilder::new();
    shed.place::<u32>("Bench");
    b.subnet_place("Shed", shed.build().unwrap());
    let net = b.build().unwrap();
    let refused = net.duplicate().expect_err("refused");
    let kinds: Vec<_> = refused
        .reasons()
        .map(|reason| match reason {
            NetError::NotSerializable { name, .. }
            | NetError::CannotDuplicate { name, .. }
            | NetError::CannotSaveSubnet { name, .. } => name.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(kinds, ["Plain", "Crates", "Shed"]);
    let type_name = std::any::type_name::<Crate>();
    assert_eq!(
        refused.to_string(),
        format!(
            "place \"Plain\" (PlaceId(0)) is not marked serializable; also, place \"Crates\" \
             (PlaceId(1)): token TokenId(0) cannot be duplicated: {type_name} does not implement \
             Nested::duplicate, so it cannot be copied; also, place \"Shed\" (PlaceId(2)) holds a \
             subnet that cannot be saved: place \"Bench\" (PlaceId(0)) is not marked serializable"
        )
    );
}

/// A net of a template: the copy its template builds is of its family, and its
/// own functions, which hold the handles of the builder that made it, work.
#[test]
fn a_copy_of_a_net_of_a_template_takes_its_original_s_handles() {
    let given: Arc<Mutex<Vec<Handles>>> = Arc::default();
    let keep = Arc::clone(&given);
    let mut templates = Templates::new();
    templates.register("Desk", move |_: &Params| {
        let mut b = NetBuilder::new();
        let handles = declare_desk(&mut b);
        keep.lock().unwrap().push(handles);
        b.build()
    });
    let mut net = templates.build("Desk", &Params::new()).unwrap();
    let at = given.lock().unwrap()[0].clone();
    let copy = net.duplicate().expect("a copy");
    let again = copy.duplicate().expect("a copy of a copy");
    for mut copy in [copy, again] {
        assert_eq!(copy.template(), Some("Desk"));
        assert_eq!(copy.press("clear", Value::None).unwrap(), Pressed::Applied);
        copy.put(at.inbox, 4);
        copy.set_amount(at.ink, 1.0).unwrap();
        let firing = copy.fire(at.sort).unwrap().expect("named");
        assert!(copy.wait(&[firing]).unwrap()[0].landed());
        assert_eq!(held(&copy, at.small), [4]);
        // The copy's own handle is the family's.
        net.put(copy.place_ref::<u32>("Inbox").unwrap(), 5);
    }
    assert_eq!(held(&net, at.inbox), [3, 30, 5, 5]);
    let mut restored = templates.restore(net.to_json().unwrap()).unwrap();
    assert!(
        matches!(
            restored.set_amount(at.ink, 1.0),
            Err(NetError::NoSuchPlace { .. })
        ),
        "a restored net is a family of its own"
    );
}

/// A template that builds another shape the second time: the copy is made where
/// the marking fits, as before, and is a family of its own, so that no handle
/// of the original is read as another place.
#[test]
fn a_copy_of_another_shape_refuses_its_original_s_handles() {
    let second = Arc::new(Mutex::new(false));
    let turned = Arc::clone(&second);
    let mut templates = Templates::new();
    templates.register("Turning", move |_: &Params| {
        let mut b = NetBuilder::new();
        let mut names = ["In", "Out"];
        if std::mem::replace(&mut *turned.lock().unwrap(), true) {
            names.reverse();
        }
        for name in names {
            let place = b.place::<u32>(name);
            b.serializable(place);
        }
        b.exposed();
        b.build()
    });
    let mut net = templates.build("Turning", &Params::new()).unwrap();
    let into = net.place_ref::<u32>("In").unwrap();
    net.put(into, 1);
    let mut copy = net.duplicate().expect("the marking fits by its names");
    let own = copy.place_ref::<u32>("In").unwrap();
    assert_ne!(own, into);
    assert_eq!(held(&copy, own), [1]);
    assert!(matches!(
        copy.try_put(into, 2),
        Err(NetError::NoSuchPlace { .. })
    ));
}

/// A control that refuses is refused in the copy too.
#[test]
fn a_control_that_injects_refuses_only_another_family() {
    let (_, theirs) = desk();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.serializable(inbox);
    let there = theirs.inbox;
    b.control(Control::button("theirs", "Theirs", move |_, _| {
        Ok(Some(Command::put(there, 1)))
    }));
    let mut copy = b.build().unwrap().duplicate().unwrap();
    assert!(matches!(
        copy.press("theirs", Value::None),
        Err(PressError::Refused(_) | PressError::Write { .. })
    ));
}

/// A function that writes in the net its token carries, by the handle of the
/// post that was first built, writes in whichever copy of it the firing takes,
/// also while the original's firing holds the original.
#[test]
fn a_function_writes_in_a_carried_copy_with_the_original_s_handle() {
    let mut post = NetBuilder::new();
    let inbox = post.place::<u32>("Inbox");
    post.serializable(inbox);
    post.port(inbox);
    let mut b = NetBuilder::new();
    let posts = b.place_nested::<Net>("Posts");
    b.serializable(posts);
    b.seed(posts, [post.build().unwrap()]);
    let gate = Gate::default();
    let held_there = gate.clone();
    let deliver = b
        .transition(
            "Deliver",
            (TakeArc::new(posts).reaching(["Inbox"]).named("post"),),
            (posts.named("posts").passing_on("post"),),
            move |post: Lent<Net>| {
                post.net().put(inbox, 8)?;
                held_there.pass();
                Ok::<_, NetError>((post.pass_on(),))
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(deliver).unwrap().expect("named");
    gate.arrivals(1);
    let mut copy = net.duplicate().expect("while the function runs");
    let inside = |net: &Net| {
        let (post, _) = net.tokens(posts.id()).next().expect("a post");
        held(net.nested(posts.id(), post).unwrap()[0].1, inbox)
    };
    assert_eq!(inside(&copy), [0_u32; 0], "as it was before the firing");
    gate.open();
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    let firing = copy.fire(deliver).unwrap().expect("named");
    assert!(copy.wait(&[firing]).unwrap()[0].landed());
    assert_eq!((inside(&net), inside(&copy)), (vec![8], vec![8]));
}

/// The nets a token carries are of their originals' families also where
/// templates build them again, at any depth.
#[test]
fn a_net_carried_in_a_copy_that_templates_build_takes_its_original_s_handles() {
    let mut desks = Templates::new();
    desks.register("Desk", |_: &Params| desk_of_a_template());
    let inner = desks.clone();
    desks.register("Van", move |_: &Params| {
        let mut b = NetBuilder::new();
        b.templates(&inner);
        let carried = b.place_nested::<Net>("Carried");
        b.serializable(carried);
        b.seed(carried, [inner.build("Desk", &Params::new()).unwrap()]);
        b.exposed();
        b.build()
    });
    let registry = desks.clone();
    let mut templates = Templates::new();
    templates.register("Street", move |_: &Params| {
        let mut b = NetBuilder::new();
        b.templates(&registry);
        let vans = b.place_nested::<Net>("Vans");
        b.serializable(vans);
        b.seed(vans, [registry.build("Van", &Params::new()).unwrap()]);
        b.build()
    });
    fn deepest(net: &Net) -> &Net {
        ["Vans", "Carried"].into_iter().fold(net, |net, name| {
            let place = net.place_named(name).expect("declared");
            let (token, _) = net.tokens(place).next().expect("a net");
            net.nested(place, token).expect("nested")[0].1
        })
    }
    let net = templates.build("Street", &Params::new()).unwrap();
    let copy = net.duplicate().expect("a copy");
    let (own, copied) = (deepest(&net), deepest(&copy));
    assert_ne!(own.id(), copied.id());
    let ink = copied.place_ref::<u32>("Inbox").unwrap();
    assert_eq!(own.place_ref::<u32>("Inbox"), Some(ink));
}

fn desk_of_a_template() -> Result<Net, petritype::BuildError> {
    let mut b = NetBuilder::new();
    declare_desk(&mut b);
    b.build()
}

/// Nets of a template in a net of none, which has no registry to build them
/// from: they are copied all the same, and are still of their template.
#[test]
fn a_net_of_no_template_is_copied_with_the_nets_a_template_built() {
    let mut desks = Templates::new();
    desks.register("Desk", |_: &Params| desk_of_a_template());
    let build = || desks.build("Desk", &Params::new()).unwrap();
    let mut b = NetBuilder::new();
    let carts = b.place_nested::<Cart>("Carts");
    b.serializable(carts);
    b.subnet_place("Office", build());
    let cart = Cart {
        name: "Bram's".to_owned(),
        desk: build(),
    };
    b.seed(carts, [cart]);
    let net = b.build().unwrap();
    let copy = net.duplicate().expect("a copy");
    for (own, copied) in inside(&net).into_iter().zip(inside(&copy)) {
        assert_eq!(copied.template(), Some("Desk"));
        assert_eq!(own.to_json().unwrap(), copied.to_json().unwrap());
        assert_eq!(
            own.place_ref::<u32>("Inbox"),
            copied.place_ref::<u32>("Inbox")
        );
    }
}

/// So where the same places have other transitions, or a transition other arcs.
#[test]
fn a_copy_with_other_transitions_or_arcs_refuses_its_original_s_handles() {
    for arcs in [false, true] {
        let second = Arc::new(Mutex::new(false));
        let mut templates = Templates::new();
        templates.register("Turning", move |_: &Params| {
            let again = std::mem::replace(&mut *second.lock().unwrap(), true);
            let mut b = NetBuilder::new();
            let inbox = b.place::<u32>("Inbox");
            b.serializable(inbox);
            let mut names = [("Keep", "letter"), ("Burn", "letter")];
            match (again, arcs) {
                (false, _) => {}
                (true, false) => names.reverse(),
                (true, true) => names[1].1 = "paper",
            }
            for (name, arc) in names {
                let take = (TakeArc::new(inbox).named(arc),);
                b.transition(name, take, (), |_: Lent<u32>| {});
            }
            b.build()
        });
        let net = templates.build("Turning", &Params::new()).unwrap();
        let keep = net.transition_named("Keep").unwrap();
        let mut copy = net.duplicate().expect("the marking fits");
        assert!(matches!(
            copy.switch_off(keep),
            Err(NetError::UnknownTransition { .. })
        ));
    }
}
