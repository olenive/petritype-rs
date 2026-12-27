//! Integration tests for the flat tuple cap at sixteen (DESIGN §5).
//!
//! The acceptance test is a till, written flat: one transition, `Serve`,
//! past twelve on both sides, with fourteen inputs (an order taken,
//! the till-open marker read, the price list as a parameter, eleven
//! shelves surveyed) and thirteen
//! outputs (a receipt, eleven restock requests, the customer served): one
//! firing per order, a restock only for an emptied shelf, nothing without
//! an order. Then the cap itself: sixteen in and sixteen out, fired once.

use std::any::type_name;

use petritype::{
    ArcInfo, ArcKind, AtMost, Count, Does, Event, FailureKind, FiringId, InputToken, Lent, Net,
    NetBuilder, NetError, OutputCount, Param, PlaceId, PlaceRef, PlacedToken, ReadArc, SurveyArc,
    TakeArc, TokenId, TransitionId,
};

use crate::support;
use support::{UNTIMED, Waiting, timeless};

/// A read arc of one token.
const READ: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::One,
};
/// A survey arc.
const SURVEY: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::All {
        at_least: 0,
        at_most: None,
    },
};
/// A take arc of one token.
const TAKE: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::One,
};

/// A customer's order: who, and the item names wanted.
#[derive(Debug, Clone, PartialEq)]
struct Order {
    customer: String,
    items: Vec<String>,
}

/// What the till prints for one order.
#[derive(Debug, Clone, PartialEq)]
struct Receipt {
    customer: String,
    total: u32,
}

/// The price list, in pence: a parameter of the net, not a place.
#[derive(Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Prices(Vec<(String, u32)>);

impl Prices {
    fn of(&self, item: &str) -> u32 {
        self.0
            .iter()
            .find(|(name, _)| *name == item)
            .map_or(0, |(_, pence)| *pence)
    }
}

/// An order for something no shelf holds.
#[derive(Debug)]
struct OutOfStock(String);

impl std::fmt::Display for OutOfStock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no shelf holds {}", self.0)
    }
}

impl std::error::Error for OutOfStock {}

/// The item each shelf stocks, `Shelf 1` to `Shelf 11` in order.
const ITEMS: [&str; 11] = [
    "milk", "bread", "eggs", "butter", "cheese", "apples", "rice", "tea", "coffee", "jam", "honey",
];

/// What `Serve` returns, by position: the receipt, one restock request per
/// shelf (an item name for a shelf this order emptied, else nothing), and
/// the customer served. Thirteen positions.
type Served = (
    Receipt,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

/// The transition function of `Serve`, one parameter per input position in
/// declaration order. The shelves are surveyed, so it works out which of
/// them the order *would* empty by striking items off its own lists of the
/// tokens it was lent; the shelves themselves are left as they were. An
/// item no shelf holds fails the firing.
#[allow(clippy::too_many_arguments)]
fn serve(
    order: Lent<Order>,
    _open: &String,
    prices: Prices,
    shelf_1: Vec<&String>,
    shelf_2: Vec<&String>,
    shelf_3: Vec<&String>,
    shelf_4: Vec<&String>,
    shelf_5: Vec<&String>,
    shelf_6: Vec<&String>,
    shelf_7: Vec<&String>,
    shelf_8: Vec<&String>,
    shelf_9: Vec<&String>,
    shelf_10: Vec<&String>,
    shelf_11: Vec<&String>,
) -> Result<Served, OutOfStock> {
    let mut shelves = [
        shelf_1, shelf_2, shelf_3, shelf_4, shelf_5, shelf_6, shelf_7, shelf_8, shelf_9, shelf_10,
        shelf_11,
    ];
    let mut emptied: [Option<String>; 11] = Default::default();
    let mut total = 0;
    for item in &order.items {
        let Some(shelf) = shelves.iter().position(|shelf| shelf.contains(&item)) else {
            return Err(OutOfStock(item.clone()));
        };
        let at = shelves[shelf].iter().position(|on| *on == item).unwrap();
        shelves[shelf].remove(at);
        if shelves[shelf].is_empty() {
            emptied[shelf] = Some(item.clone());
        }
        total += prices.of(item);
    }
    let [r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r11] = emptied;
    let receipt = Receipt {
        customer: order.customer.clone(),
        total,
    };
    Ok((
        receipt,
        r1,
        r2,
        r3,
        r4,
        r5,
        r6,
        r7,
        r8,
        r9,
        r10,
        r11,
        order.customer.clone(),
    ))
}

/// The till's places and its one transition.
struct Till {
    orders: PlaceRef<Order>,
    till_open: PlaceRef<String>,
    shelves: [PlaceRef<String>; 11],
    receipts: PlaceRef<Receipt>,
    restock: [PlaceRef<String>; 11],
    served: PlaceRef<String>,
    serve: TransitionId,
}

/// The till, built: the till open, every other place empty, and `Serve`
/// restoring what it took when it fails.
fn till() -> (Net, Till) {
    let mut b = NetBuilder::new();
    let orders = b.place::<Order>("Orders");
    let till_open = b.place::<String>("Till Open");
    let shelves: [PlaceRef<String>; 11] =
        std::array::from_fn(|i| b.place(format!("Shelf {}", i + 1)));
    let receipts = b.place::<Receipt>("Receipts");
    let restock: [PlaceRef<String>; 11] =
        std::array::from_fn(|i| b.place(format!("Restock {}", i + 1)));
    let served = b.place::<String>("Served");
    b.param(
        "prices",
        Prices(vec![
            (s("milk"), 120),
            (s("bread"), 250),
            (s("eggs"), 300),
            (s("rice"), 180),
        ]),
    );
    b.seed(till_open, [s("open")]);
    // Orders come in, shelves are stocked and the till is closed from
    // outside: each is a port.
    b.port(orders);
    b.port(till_open);
    for shelf in shelves {
        b.port(shelf);
    }

    let [s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11] = shelves;
    let [r1, r2, r3, r4, r5, r6, r7, r8, r9, r10, r11] = restock;
    let transition = b
        .transition(
            "Serve",
            (
                TakeArc::new(orders).named("orders"),
                ReadArc::new(till_open).named("till_open"),
                Param::<Prices>::named("prices"),
                SurveyArc::new(s1).named("s1"),
                SurveyArc::new(s2).named("s2"),
                SurveyArc::new(s3).named("s3"),
                SurveyArc::new(s4).named("s4"),
                SurveyArc::new(s5).named("s5"),
                SurveyArc::new(s6).named("s6"),
                SurveyArc::new(s7).named("s7"),
                SurveyArc::new(s8).named("s8"),
                SurveyArc::new(s9).named("s9"),
                SurveyArc::new(s10).named("s10"),
                SurveyArc::new(s11).named("s11"),
            ),
            (
                receipts.named("receipts"),
                r1.named("r1").at_most(1),
                r2.named("r2").at_most(1),
                r3.named("r3").at_most(1),
                r4.named("r4").at_most(1),
                r5.named("r5").at_most(1),
                r6.named("r6").at_most(1),
                r7.named("r7").at_most(1),
                r8.named("r8").at_most(1),
                r9.named("r9").at_most(1),
                r10.named("r10").at_most(1),
                r11.named("r11").at_most(1),
                served.named("served"),
            ),
            serve,
        )
        .id();
    // One arc takes, so `Serve` is no source.
    b.assert_no_source_transitions();
    let net = b.build().expect("the till builds");
    let till = Till {
        orders,
        till_open,
        shelves,
        receipts,
        restock,
        served,
        serve: transition,
    };
    (net, till)
}

fn s(text: &str) -> String {
    text.to_owned()
}

fn order(customer: &str, items: &[&str]) -> Order {
    Order {
        customer: s(customer),
        items: items.iter().copied().map(s).collect(),
    }
}

/// Every shelf stocked with `count` of its item.
fn stock(net: &mut Net, till: &Till, count: usize) {
    for (shelf, item) in till.shelves.into_iter().zip(ITEMS) {
        net.set_tokens(shelf, vec![s(item); count]);
    }
}

/// The tokens of a place, cloned, in queue order.
fn tokens<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<T>(place.id(), id).unwrap().clone())
        .collect()
}

/// The ids of a place's tokens, in queue order.
fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

fn input(arc: usize, place: PlaceId, id: TokenId, does: Does) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does,
    }
}

/// How many tokens each restock place holds, `Restock 1` first.
fn restock_counts(net: &Net, till: &Till) -> Vec<usize> {
    till.restock
        .iter()
        .map(|place| net.count(place.id()))
        .collect()
}

// ----- the till ----------------------------------------------------------------

/// Every shelf holds two, and Ada orders milk and bread: one receipt priced
/// from the parameter, one `Served`, no restock, and the shelves untouched.
#[test]
fn one_order_makes_one_receipt_and_no_restock() {
    let (mut net, till) = till();
    stock(&mut net, &till, 2);
    let shelves_before: Vec<Vec<TokenId>> =
        till.shelves.iter().map(|&shelf| ids(&net, shelf)).collect();
    net.put(till.orders, order("Ada", &["milk", "bread"]));

    assert_eq!(net.step_one().unwrap(), Some(till.serve));
    assert_eq!(
        tokens(&net, till.receipts),
        [Receipt {
            customer: s("Ada"),
            total: 120 + 250
        }]
    );
    assert_eq!(tokens(&net, till.served), ["Ada"]);
    assert_eq!(restock_counts(&net, &till), [0; 11], "no shelf emptied");
    assert_eq!(net.count(till.orders.id()), 0, "the order taken");
    assert_eq!(tokens(&net, till.till_open), ["open"], "the marker read");
    let shelves_after: Vec<Vec<TokenId>> =
        till.shelves.iter().map(|&shelf| ids(&net, shelf)).collect();
    assert_eq!(shelves_after, shelves_before, "surveyed, not touched");

    assert_eq!(net.step_one().unwrap(), None, "quiescent");
}

/// One shelf holds a single item and the order takes it: that shelf's
/// restock place, and no other, gets the item's name.
#[test]
fn a_shelf_the_order_empties_is_restocked_and_no_other() {
    let (mut net, till) = till();
    stock(&mut net, &till, 2);
    net.set_tokens(till.shelves[6], [s("rice")]);
    net.put(till.orders, order("Bo", &["rice", "eggs"]));

    assert_eq!(net.step_one().unwrap(), Some(till.serve));
    let mut expected = [0; 11];
    expected[6] = 1;
    assert_eq!(restock_counts(&net, &till), expected);
    assert_eq!(tokens(&net, till.restock[6]), ["rice"]);
    assert_eq!(
        tokens(&net, till.receipts),
        [Receipt {
            customer: s("Bo"),
            total: 180 + 300
        }]
    );
    assert_eq!(tokens(&net, till.served), ["Bo"]);
}

/// With `Orders` empty `Serve` is not enabled, however full the shelves;
/// an order makes it enabled, and the read of the till-open marker still
/// holds it back when the till is closed.
#[test]
fn serve_waits_for_an_order_however_full_the_shelves() {
    let (mut net, till) = till();
    assert!(
        !net.transition_status(till.serve).unwrap().enabled,
        "empty shelves, no order"
    );
    for count in [1, 5, 50] {
        stock(&mut net, &till, count);
        assert!(
            !net.transition_status(till.serve).unwrap().enabled,
            "{count} on every shelf"
        );
        assert!(net.enabled().is_empty());
    }
    assert_eq!(net.step_one().unwrap(), None);

    net.put(till.orders, order("Ada", &["milk"]));
    assert_eq!(net.enabled(), [till.serve]);
    stock(&mut net, &till, 0);
    assert_eq!(net.enabled(), [till.serve], "empty shelves are fine");

    net.set_tokens(till.till_open, Vec::<String>::new());
    assert!(
        !net.transition_status(till.serve).unwrap().enabled,
        "the till is closed"
    );
}

/// An order for something no shelf holds fails the transition function.
/// `Serve` restores what it took, which is the order and nothing else: the
/// marker was read and the shelves surveyed, so neither lost a token, and
/// no output place gained one.
#[test]
fn a_failing_serve_restores_the_order_and_nothing_else() {
    let (mut net, till) = till();
    net.record_events(true);
    stock(&mut net, &till, 2);
    let marker = ids(&net, till.till_open);
    let shelves_before: Vec<Vec<TokenId>> =
        till.shelves.iter().map(|&shelf| ids(&net, shelf)).collect();
    let wanted = net.put(till.orders, order("Cy", &["milk", "caviar"]));
    net.drain_events().for_each(drop);

    let failure = net.fire_and_wait(till.serve).expect_err("out of stock");
    assert!(matches!(failure, NetError::FiringFailed(_)));
    let events: Vec<Event> = timeless(net.drain_events());
    // The take, the read of the marker, then every token each survey lent.
    let mut taken_and_read = vec![
        input(0, till.orders.id(), wanted, Does::Take),
        input(1, till.till_open.id(), marker[0], Does::Read),
    ];
    for (arc, (shelf, lent)) in (2..).zip(till.shelves.iter().zip(&shelves_before)) {
        taken_and_read.extend(
            lent.iter()
                .map(|&id| input(arc, shelf.id(), id, Does::Read)),
        );
    }
    let firing = FiringId::new(1);
    assert_eq!(
        events,
        [
            Event::Launched {
                firing,
                transition: till.serve,
                launched_at: UNTIMED,
                tokens: Some(taken_and_read),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing,
                transition: till.serve,
                kind: FailureKind::TransitionFunction,
                error: "no shelf holds caviar".into(),
                put_back: vec![PlacedToken {
                    arc: 0,
                    place: till.orders.id(),
                    id: wanted,
                }],
                abandoned: false,
                amounts: vec![],
            },
        ]
    );

    assert_eq!(ids(&net, till.orders), [wanted], "the order is back");
    assert_eq!(
        tokens(&net, till.orders),
        [order("Cy", &["milk", "caviar"])]
    );
    assert_eq!(ids(&net, till.till_open), marker);
    let shelves_after: Vec<Vec<TokenId>> =
        till.shelves.iter().map(|&shelf| ids(&net, shelf)).collect();
    assert_eq!(shelves_after, shelves_before);
    assert_eq!(net.count(till.receipts.id()), 0);
    assert_eq!(net.count(till.served.id()), 0);
    assert_eq!(restock_counts(&net, &till), [0; 11]);
}

/// The topology carries every input and output of `Serve` in declaration
/// order. Of its fourteen input positions thirteen are arcs (the take,
/// the read and the eleven surveys), and one is the price list, which
/// is an input of the transition but not an arc of the net (DESIGN §10),
/// so it is listed under `params` instead. Its thirteen outputs are thirteen
/// output arcs, in the order of the tuple the transition function returns.
#[test]
fn the_topology_lists_every_input_and_output_in_order() {
    let (net, till) = till();
    let topology = net.topology();
    let serve = &topology.transitions[0];
    assert_eq!(serve.id, till.serve);
    assert_eq!(serve.name, "Serve");

    let mut inputs = vec![(till.orders.id(), TAKE), (till.till_open.id(), READ)];
    inputs.extend(till.shelves.iter().map(|shelf| (shelf.id(), SURVEY)));
    assert_eq!(serve.inputs, inputs);
    assert_eq!(serve.params, [type_name::<Prices>()]);
    assert_eq!(serve.inputs.len() + serve.params.len(), 14);
    assert_eq!(serve.filters, vec![None; 13]);

    let mut outputs = vec![till.receipts.id()];
    outputs.extend(till.restock.iter().map(|place| place.id()));
    outputs.push(till.served.id());
    assert_eq!(serve.outputs, outputs);

    let mut input_names = vec!["orders".to_owned(), "till_open".to_owned()];
    input_names.extend((1..=11).map(|shelf| format!("s{shelf}")));
    let mut output_names = vec!["receipts".to_owned()];
    output_names.extend((1..=11).map(|shelf| format!("r{shelf}")));
    output_names.push("served".to_owned());
    assert_eq!(serve.input_names, input_names);
    assert_eq!(serve.output_names, output_names);
    let input_arcs: Vec<_> = inputs
        .iter()
        .zip(input_names)
        .map(|(&(place, kind), name)| ArcInfo::Input {
            name,
            place,
            transition: till.serve,
            kind,
            filter: None,
            reaches: Vec::new(),
            cancels_reserved: false,
        })
        .collect();
    // A restock arc carries a token or none; the receipt and the customer
    // served, one each.
    let none_or_one = OutputCount::Range {
        at_least: 0,
        at_most: AtMost::Number(1),
    };
    let mut counts = vec![OutputCount::ONE];
    counts.extend(std::iter::repeat_n(none_or_one, 11));
    counts.push(OutputCount::ONE);
    let output_arcs: Vec<_> = outputs
        .iter()
        .zip(output_names)
        .zip(counts)
        .map(|((&place, name), count)| ArcInfo::Output {
            name,
            transition: till.serve,
            place,
            count,
            passes_on: None,
        })
        .collect();
    assert_eq!(input_arcs.len(), 13);
    assert_eq!(output_arcs.len(), 13);
    let expected: Vec<ArcInfo> = input_arcs.into_iter().chain(output_arcs).collect();
    assert_eq!(topology.arcs, expected);
    assert_eq!(net.arcs().collect::<Vec<_>>(), expected);
}

// ----- the cap ------------------------------------------------------------------

/// Sixteen take arcs in, sixteen places out, and a transition function that
/// returns a sixteen-tuple by position, reversed, so that every position
/// past twelve has to land where it was declared.
#[test]
fn sixteen_in_and_sixteen_out_fire_once() {
    let mut b = NetBuilder::new();
    let ins: [PlaceRef<u32>; 16] = std::array::from_fn(|i| b.place(format!("In {i}")));
    let outs: [PlaceRef<u32>; 16] = std::array::from_fn(|i| b.place(format!("Out {i}")));
    for (n, place) in (0..).zip(ins) {
        b.seed(place, [n]);
    }
    let sixteen = b
        .transition(
            "Sixteen",
            (
                TakeArc::new(ins[0]).named("ins_0"),
                TakeArc::new(ins[1]).named("ins_1"),
                TakeArc::new(ins[2]).named("ins_2"),
                TakeArc::new(ins[3]).named("ins_3"),
                TakeArc::new(ins[4]).named("ins_4"),
                TakeArc::new(ins[5]).named("ins_5"),
                TakeArc::new(ins[6]).named("ins_6"),
                TakeArc::new(ins[7]).named("ins_7"),
                TakeArc::new(ins[8]).named("ins_8"),
                TakeArc::new(ins[9]).named("ins_9"),
                TakeArc::new(ins[10]).named("ins_10"),
                TakeArc::new(ins[11]).named("ins_11"),
                TakeArc::new(ins[12]).named("ins_12"),
                TakeArc::new(ins[13]).named("ins_13"),
                TakeArc::new(ins[14]).named("ins_14"),
                TakeArc::new(ins[15]).named("ins_15"),
            ),
            (
                outs[0].named("outs_0").passing_on("ins_15"),
                outs[1].named("outs_1").passing_on("ins_14"),
                outs[2].named("outs_2").passing_on("ins_13"),
                outs[3].named("outs_3").passing_on("ins_12"),
                outs[4].named("outs_4").passing_on("ins_11"),
                outs[5].named("outs_5").passing_on("ins_10"),
                outs[6].named("outs_6").passing_on("ins_9"),
                outs[7].named("outs_7").passing_on("ins_8"),
                outs[8].named("outs_8").passing_on("ins_7"),
                outs[9].named("outs_9").passing_on("ins_6"),
                outs[10].named("outs_10").passing_on("ins_5"),
                outs[11].named("outs_11").passing_on("ins_4"),
                outs[12].named("outs_12").passing_on("ins_3"),
                outs[13].named("outs_13").passing_on("ins_2"),
                outs[14].named("outs_14").passing_on("ins_1"),
                outs[15].named("outs_15").passing_on("ins_0"),
            ),
            |a0: Lent<u32>,
             a1: Lent<u32>,
             a2: Lent<u32>,
             a3: Lent<u32>,
             a4: Lent<u32>,
             a5: Lent<u32>,
             a6: Lent<u32>,
             a7: Lent<u32>,
             a8: Lent<u32>,
             a9: Lent<u32>,
             a10: Lent<u32>,
             a11: Lent<u32>,
             a12: Lent<u32>,
             a13: Lent<u32>,
             a14: Lent<u32>,
             a15: Lent<u32>| {
                (
                    a15.pass_on(),
                    a14.pass_on(),
                    a13.pass_on(),
                    a12.pass_on(),
                    a11.pass_on(),
                    a10.pass_on(),
                    a9.pass_on(),
                    a8.pass_on(),
                    a7.pass_on(),
                    a6.pass_on(),
                    a5.pass_on(),
                    a4.pass_on(),
                    a3.pass_on(),
                    a2.pass_on(),
                    a1.pass_on(),
                    a0.pass_on(),
                )
            },
        )
        .id();
    let mut net = b.build().unwrap();

    let info = net.transitions().next().unwrap().1;
    assert_eq!((info.inputs.len(), info.outputs.len()), (16, 16));

    assert_eq!(net.enabled(), [sixteen]);
    net.fire_and_wait(sixteen).unwrap();
    for place in ins {
        assert_eq!(net.count(place.id()), 0, "every input taken");
    }
    let landed: Vec<Vec<u32>> = outs.iter().map(|&place| tokens(&net, place)).collect();
    let expected: Vec<Vec<u32>> = (0..16).rev().map(|n| vec![n]).collect();
    assert_eq!(landed, expected, "Out i holds what In 15 - i held");
    assert!(net.enabled().is_empty());
}
