//! A key that fails as a net its token carries changes goes on from the
//! call as a panic whose payload is a `KeyRefused`. The panic hook, which
//! prints the line a program that ends on a panic leaves, is told of each
//! failure once: a key function's own panic as it happens, and a key that
//! is not finite, which nothing panicked with, by the call that meets it,
//! in the words of the `KeyRefused`, naming the key, the place, the token
//! and why. A failure the call only logs, or a run hands back, is no panic,
//! and is told to no hook.
//!
//! Each case runs in a process of its own, this test's program asked for
//! one case, whose standard error the test reads.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::process::Command;

use petritype::{
    KeyFault, KeyRefused, Lent, Net, NetBuilder, PlaceRef, Stepping, TakeArc, TokenId,
};

/// The variable that asks this program for one case, by its name.
const CASE: &str = "PETRITYPE_TEST_A_KEY_THAT_ENDS_A_PROGRAM";

/// The words the call has for a tank at 50.
const NOT_FINITE: &str = "the key \"level\" of token 0 in place \"Tanks\" is inf: a number with a \
                          fraction is finite; the token's net changed, and it rests without keys";

/// A place of tanks, each a net whose `Level` holds amounts, keyed by the
/// sum, which is an infinity at 50 and panics below empty. The tank's
/// `Pour`, inline, lands what its `Tap` holds in its `Level`.
struct Tanks {
    net: Net,
    tanks: PlaceRef<Net>,
    level: PlaceRef<i64>,
    token: TokenId,
}

fn tanks(tap_holds: i64) -> Tanks {
    let mut b = NetBuilder::new();
    b.exposed();
    let level = b.place::<i64>("Level");
    let tap = b.place::<i64>("Tap");
    b.seed(level, [1]);
    b.seed(tap, [tap_holds]);
    b.transition(
        "Pour",
        (TakeArc::new(tap).named("amount"),),
        (level.named("out").passing_on("amount"),),
        |amount: Lent<i64>| (amount.pass_on(),),
    )
    .inline();
    let tank = b.build().expect("a tank");
    let mut b = NetBuilder::new();
    b.exposed();
    let tanks = b.place_nested::<Net>("Tanks");
    b.stepping(tanks, Stepping::InnerFirst);
    b.key(tanks, "level", |tank: &Net| {
        let level = tank.place_named("Level").expect("Level");
        let total: i64 = tank
            .tokens(level)
            .map(|(id, _)| *tank.token::<i64>(level, id).expect("an amount"))
            .sum();
        assert!(total >= 0, "a tank below empty");
        if total == 50 {
            f64::INFINITY
        } else {
            total as f64
        }
    });
    b.seed(tanks, [tank]);
    let mut net = b.build().expect("a place of tanks");
    net.check_kept_answers(false);
    let (token, _) = net.tokens(tanks.id()).next().expect("a tank");
    Tanks {
        net,
        tanks,
        level,
        token,
    }
}

impl Tanks {
    /// Puts `amount` in the tank's `Level`.
    fn pour(&mut self, amount: i64) {
        self.net
            .nested_scope(self.tanks.id(), self.token, |nets| {
                nets[0].1.put(self.level, amount);
            })
            .expect("the tank is there");
    }
}

/// A region whose `Sites` holds `site`, keyed by its `depth`: `depth`'s
/// answer once a firing has changed the site, and 0 as it lands.
fn region(site: Net, depth: fn(&Net) -> f64) -> (Net, PlaceRef<Net>, TokenId) {
    let mut b = NetBuilder::new();
    b.exposed();
    let sites = b.place_nested::<Net>("Sites");
    b.key(sites, "depth", move |site: &Net| {
        if site.state_counter() == 0 {
            0.0
        } else {
            depth(site)
        }
    });
    b.seed(sites, [site]);
    let mut net = b.build().expect("a region");
    net.check_kept_answers(false);
    let (site, _) = net.tokens(sites.id()).next().expect("a site");
    (net, sites, site)
}

/// What the program does in one case, before it ends on the panic that
/// comes of it, if any does.
type Case = fn();

const CASES: [(&str, Case); 9] = [
    ("not finite", || tanks(49).pour(49)),
    ("its function panics", || tanks(49).pour(-10)),
    ("not finite, by a firing inside", || {
        drop(tanks(49).net.fire(None));
    }),
    ("caught, its payload read, and gone on", || {
        let caught = catch_unwind(AssertUnwindSafe(|| tanks(49).pour(49)));
        let payload = caught.expect_err("the key fails");
        let refused = payload.downcast_ref::<KeyRefused>().expect("a KeyRefused");
        assert!(matches!(refused.why, KeyFault::NotFinite(_)));
        resume_unwind(payload);
    }),
    ("through a scope of a net around", || {
        let Tanks {
            net,
            tanks,
            level,
            token,
        } = tanks(49);
        let (mut net, sites, site) = region(net, |_| 1.0);
        net.nested_scope(sites.id(), site, |nets| {
            nets[0]
                .1
                .nested_scope(tanks.id(), token, |nets| {
                    nets[0].1.put(level, 49);
                })
                .expect("the tank");
        })
        .expect("the site");
    }),
    ("two in one call, neither finite", || {
        let (mut net, ..) = region(tanks(49).net, |_| f64::NEG_INFINITY);
        drop(net.fire(None));
    }),
    ("two in one call, one of them panicking", || {
        let (mut net, ..) = region(tanks(-10).net, |_| f64::NEG_INFINITY);
        drop(net.fire(None));
    }),
    ("beside the call's own panic", || {
        let mut f = tanks(49);
        let level = f.level;
        let _ = f.net.nested_scope(f.tanks.id(), f.token, |nets| {
            nets[0].1.put(level, 49);
            panic!("the closure broke");
        });
    }),
    ("handed back by a run", || {
        use petritype::drivers::{self, DriverError, Limits, Mode};
        let ran = drivers::run(&mut tanks(49).net, Mode::Sequential, Limits::default());
        assert!(matches!(ran, Err(DriverError::KeyRefused { .. })));
    }),
];

/// Does one case, asked for by [`CASE`], and nothing otherwise.
#[test]
fn one_case_in_a_process_of_its_own() {
    let Ok(name) = std::env::var(CASE) else {
        return;
    };
    let (_, case) = CASES
        .iter()
        .find(|(each, _)| *each == name)
        .expect("a case");
    case();
}

/// What the process that does `case` writes to its standard error, and
/// whether it ended on a panic.
fn written(case: &str) -> (String, bool) {
    let program = std::env::current_exe().expect("this test's program");
    let done = Command::new(program)
        .args(["--exact", "--nocapture", "one_case_in_a_process_of_its_own"])
        .env(CASE, case)
        .env("RUST_BACKTRACE", "0")
        .output()
        .expect("the program runs");
    let written = String::from_utf8(done.stderr).expect("text");
    (written, !done.status.success())
}

/// Each failure's words, the lines that hold them and how many panics the
/// hook told of, in each case.
#[test]
fn an_uncaught_key_failure_is_printed_once() {
    let mut told = Vec::new();
    for (case, _) in CASES {
        let (written, panicked) = written(case);
        let lines = |words: &str| written.lines().filter(|line| line.contains(words)).count();
        assert_eq!(
            panicked,
            case != "handed back by a run",
            "{case}: {written}"
        );
        told.push((
            case,
            written.lines().filter(|line| *line == NOT_FINITE).count(),
            lines("key \"depth\" of token 0 in place \"Sites\" is -inf"),
            lines("a tank below empty"),
            lines("the closure broke"),
            lines("panicked at"),
        ));
    }
    assert_eq!(
        told,
        [
            ("not finite", 1, 0, 0, 0, 1),
            ("its function panics", 0, 0, 1, 0, 1),
            ("not finite, by a firing inside", 1, 0, 0, 0, 1),
            ("caught, its payload read, and gone on", 1, 0, 0, 0, 1),
            ("through a scope of a net around", 1, 0, 0, 0, 1),
            ("two in one call, neither finite", 0, 1, 0, 0, 1),
            ("two in one call, one of them panicking", 0, 1, 1, 0, 2),
            ("beside the call's own panic", 0, 0, 0, 1, 1),
            ("handed back by a run", 0, 0, 0, 0, 0),
        ]
    );
}
