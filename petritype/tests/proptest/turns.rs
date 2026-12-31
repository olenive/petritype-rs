//! A net and the nets inside it launch in turn (`rules/nets-inside-nets.md` 1,
//! 22 and 23), against a plain reckoning: a tree of nets, some of them driven,
//! in fires that leave the choice to the net, runs of one firing, and
//! concurrent runs up to a number of launches, while nets are given more to do
//! and places made driven and autonomous again.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use proptest::prelude::*;

use petritype::drivers::{self, Limits, Mode};
use petritype::{Event, Inside, Lent, Net, NetBuilder, NetId, TakeArc};

use crate::common::config;

/// A net to build: how many firings it has to make, and the nets inside it,
/// each in a place of its own with whether it is autonomous.
#[derive(Debug, Clone)]
struct Shape {
    own: u32,
    inside: Vec<(bool, Shape)>,
}

fn arb_shape() -> impl Strategy<Value = Shape> {
    let leaf = (0..4_u32).prop_map(|own| Shape {
        own,
        inside: Vec::new(),
    });
    leaf.prop_recursive(3, 10, 3, |inner| {
        let inside = (prop::bool::weighted(0.75), inner);
        (0..4_u32, prop::collection::vec(inside, 0..4))
            .prop_map(|(own, inside)| Shape { own, inside })
    })
}

#[derive(Debug, Clone)]
enum Op {
    Fire,
    RunOne,
    /// A concurrent run up to so many launches.
    Together(u64),
    /// So many more firings for a net.
    Feed(usize, u32),
    /// Whether a place of a net has its nets autonomous.
    Say(usize, usize, bool),
}

fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => Just(Op::Fire),
        3 => Just(Op::RunOne),
        3 => (1..8_u64).prop_map(Op::Together),
        2 => (any::<usize>(), 1..3_u32).prop_map(|(net, more)| Op::Feed(net, more)),
        2 => (any::<usize>(), any::<usize>(), any::<bool>())
            .prop_map(|(net, place, autonomous)| Op::Say(net, place, autonomous)),
    ]
}

/// A net as the plain reckoning has it, by its number.
struct Reckoned {
    own: u32,
    inside: Vec<(bool, usize)>,
    /// The member that last took a turn: a net's number, its own for itself.
    last: Option<usize>,
    /// Which place to go through, from the outermost net down.
    way: Vec<usize>,
}

struct Tree(Vec<Reckoned>);

/// What one round of a concurrent run has done so far.
#[derive(Default)]
struct Round {
    /// The order of each net's round, as the round first came to it.
    orders: HashMap<usize, Vec<usize>>,
    /// The nets whose one transition is in flight.
    launched: HashSet<usize>,
}

impl Tree {
    /// Adds `shape` and the nets inside it, and gives its number.
    fn add(&mut self, shape: &Shape, way: &[usize]) -> usize {
        let number = self.0.len();
        self.0.push(Reckoned {
            own: shape.own,
            inside: Vec::new(),
            last: None,
            way: way.to_vec(),
        });
        for (at, (autonomous, inner)) in shape.inside.iter().enumerate() {
            let inner = self.add(inner, &[way, &[at]].concat());
            self.0[number].inside.push((*autonomous, inner));
        }
        number
    }

    /// The members of the round of `net`, itself first, turned to begin after
    /// the one that last took a turn.
    fn round(&self, net: usize) -> Vec<usize> {
        let here = &self.0[net];
        let inside = here.inside.iter().filter(|(autonomous, _)| *autonomous);
        let mut members: Vec<usize> = [net].into_iter().chain(inside.map(|(_, n)| *n)).collect();
        let last = members.iter().position(|each| Some(*each) == here.last);
        members.rotate_left(last.map_or(0, |at| at + 1));
        members
    }

    /// The net that a deep step of `net` fires in, if any.
    fn turn(&mut self, net: usize) -> Option<usize> {
        for member in self.round(net) {
            let fired = match member == net {
                true if self.0[net].own > 0 => {
                    self.0[net].own -= 1;
                    Some(net)
                }
                true => None,
                false => self.turn(member),
            };
            if fired.is_some() {
                self.0[net].last = Some(member);
                return fired;
            }
        }
        None
    }

    /// A turn of `net` in a round of a concurrent run: whether anything
    /// launched, each launch added to `heard`, of at most `most`.
    fn visit(
        &mut self,
        net: usize,
        round: &mut Round,
        heard: &mut Vec<usize>,
        most: usize,
    ) -> bool {
        let order = match round.orders.get(&net) {
            Some(order) => order.clone(),
            None => self.round(net),
        };
        round.orders.insert(net, order.clone());
        let mut any = false;
        for member in order {
            if heard.len() == most {
                break;
            }
            let launched = if member != net {
                self.visit(member, round, heard, most)
            } else if self.0[net].own > 0 && round.launched.insert(net) {
                self.0[net].own -= 1;
                heard.push(net);
                true
            } else {
                false
            };
            if launched {
                self.0[net].last = Some(member);
                any = true;
            }
        }
        any
    }

    /// The nets a concurrent run up to `most` launches launches in.
    fn together(&mut self, most: usize) -> Vec<usize> {
        let mut heard = Vec::new();
        loop {
            let before = heard.len();
            let mut round = Round::default();
            while self.visit(0, &mut round, &mut heard, most) {}
            if heard.len() == before || heard.len() == most {
                return heard;
            }
        }
    }
}

/// `shape` built, a place that holds a net and a subnet place by turns, each
/// net's id noted in `ids` in the order [`Tree::add`] numbers them.
fn built(shape: &Shape, ids: &mut Vec<Option<NetId>>) -> Net {
    let number = ids.len();
    ids.push(None);
    let mut b = NetBuilder::new();
    b.exposed();
    for (at, (autonomous, inner)) in shape.inside.iter().enumerate() {
        let inner = built(inner, ids);
        if at % 2 == 0 {
            let place = b.place_nested::<Net>(format!("Inside {at}"));
            b.seed(place, [inner]);
            b.autonomous(place, *autonomous);
        } else {
            let place = b.subnet_place(format!("Inside {at}"), inner);
            b.autonomous(place, *autonomous);
        }
    }
    let work = b.place::<u32>("In");
    b.seed(work, 0..shape.own);
    b.transition(
        "Work",
        (TakeArc::new(work).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    let net = b.build().expect("a net");
    ids[number] = Some(net.id());
    net
}

/// Calls `f` with the net at `way`.
fn at<R>(net: &mut Net, way: &[usize], f: impl FnOnce(&mut Net) -> R) -> R {
    let Some((first, rest)) = way.split_first() else {
        return f(net);
    };
    let place = net
        .place_named(&format!("Inside {first}"))
        .expect("declared");
    if net.subnet(place).is_some() {
        return net
            .subnet_scope(place, |net| at(net, rest, f))
            .expect("free");
    }
    let (token, _) = net.tokens(place).next().expect("the net inside");
    net.nested_scope(place, token, |nets| at(nets[0].1, rest, f))
        .expect("free")
}

proptest! {
    #![proptest_config(config(96))]

    #[test]
    fn a_net_and_the_nets_inside_it_fire_in_turn_as_a_plain_reckoning_has_it(
        shape in arb_shape(),
        ops in prop::collection::vec(arb_op(), 1..24),
    ) {
        let mut tree = Tree(Vec::new());
        tree.add(&shape, &[]);
        let mut ids = Vec::new();
        let mut net = built(&shape, &mut ids);
        net.check_kept_answers(true);
        let heard: Arc<Mutex<Vec<NetId>>> = Arc::default();
        let hears = Arc::clone(&heard);
        net.observe_with(
            move |event, _, at| {
                if matches!(event, Event::Launched { .. }) {
                    hears.lock().unwrap().push(at.id());
                }
            },
            Inside::Yes,
        );
        let run = |net: &mut Net, mode, most| {
            let limits = Limits {
                stop_after_n_firings: Some(most),
                ..Limits::default()
            };
            drivers::run(net, mode, limits).expect("nothing fails");
        };
        for op in ops {
            let expected: Vec<usize> = match &op {
                Op::Fire => {
                    net.fire(None).expect("nothing fails");
                    tree.turn(0).into_iter().collect()
                }
                Op::RunOne => {
                    run(&mut net, Mode::Sequential, 1);
                    tree.turn(0).into_iter().collect()
                }
                Op::Together(most) => {
                    run(&mut net, Mode::Concurrent, *most);
                    tree.together(usize::try_from(*most).unwrap())
                }
                Op::Feed(which, more) => {
                    let fed = which % tree.0.len();
                    tree.0[fed].own += more;
                    let way = tree.0[fed].way.clone();
                    at(&mut net, &way, |net| {
                        let work = net.place_ref::<u32>("In").expect("declared");
                        net.extend(work, 0..*more);
                    });
                    Vec::new()
                }
                Op::Say(which, place, autonomous) => {
                    let said = which % tree.0.len();
                    let places = tree.0[said].inside.len();
                    if places > 0 {
                        let place = place % places;
                        tree.0[said].inside[place].0 = *autonomous;
                        let way = tree.0[said].way.clone();
                        at(&mut net, &way, |net| {
                            let place = net.place_named(&format!("Inside {place}"));
                            net.set_autonomous(place.expect("declared"), *autonomous)
                                .expect("it holds nets");
                        });
                    }
                    Vec::new()
                }
            };
            let launched: Vec<NetId> = std::mem::take(&mut *heard.lock().unwrap());
            let expected: Vec<NetId> = expected.into_iter().filter_map(|number| ids[number]).collect();
            prop_assert_eq!(launched, expected, "{:?}", op);
        }
    }
}
