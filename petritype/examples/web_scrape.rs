//! A hypothetical web scrape: fetch, classify, and rescue the odd ones.
//!
//! A port of the Python library's hypothetical web scrape. The fetches are
//! simulated, as they are there: the point is the shape of the pipeline, not
//! the network.
//!
//! What it demonstrates: a token branching **by type**, twice over.
//! `Classify` returns either a [`SuccessfulScrape`] or an
//! [`UncertainScrapeResult`], and `Special Cases` turns an uncertain one into
//! either a success or a [`FailedScrape`]. In Python those are `Union[...]`
//! return annotations resolved by reflection; in Rust they are
//! [`#[derive(Routed)]`](petritype::Routed) enums, whose payload types are
//! matched to output arcs when the transition is declared, so a route with
//! nowhere to go is a build error rather than a surprise at run time.
//!
//! Note that a *failed* scrape here is ordinary data routed to a place, not a
//! failed firing (DESIGN §7): an expected bad outcome is a token like any
//! other.
//!
//! This port's scraper is polite: `Scrape` is a timed transition,
//! [`Timing::every`] two seconds, so it fetches one page every two seconds
//! on the net's clock and no sooner. Its box draws the timing
//! as a row, `every 2s`. The net goes by a simulated clock that stands
//! still at [`start`]; a run given `until` moves it from one due instant to
//! the next and ends at `until`, so it takes no real time. Each scrape is
//! stamped with the instant its firing was due, which the firing tells
//! ([`FiringInfo::due_at`]).

use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    AskFiring, BuildError, Clock, FiringInfo, Lent, Net, NetBuilder, PlaceRef, Routed, TakeArc,
    Timing,
};

/// Where the net's clock starts: 2027-01-15T08:00:00Z.
fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// How often `Scrape` may fetch a page.
const FETCH_EVERY: Duration = Duration::from_secs(2);

/// What to scrape.
#[derive(Debug, Clone, PartialEq)]
struct ScrapeParameters {
    url: String,
}

/// What came back, before anyone has judged it, and when it was fetched.
#[derive(Debug, Clone, PartialEq)]
struct ScrapedData {
    parameters: ScrapeParameters,
    data: String,
    at: SystemTime,
}

/// Judged good.
#[derive(Debug, Clone, PartialEq)]
struct SuccessfulScrape {
    parameters: ScrapeParameters,
    result: ScrapedData,
}

/// Judged neither good nor bad; `Special Cases` decides.
#[derive(Debug, Clone, PartialEq)]
struct UncertainScrapeResult {
    parameters: ScrapeParameters,
    result: ScrapedData,
}

/// Judged bad, with the reason.
#[derive(Debug, Clone, PartialEq)]
struct FailedScrape {
    parameters: ScrapeParameters,
    result: ScrapedData,
    error: String,
}

/// What `Classify` returns: good, or not yet decided.
#[derive(Routed)]
enum Classified {
    Successful(SuccessfulScrape),
    Uncertain(UncertainScrapeResult),
}

/// What `Special Cases` returns: rescued, or given up on.
#[derive(Routed)]
enum Resolution {
    Successful(SuccessfulScrape),
    Failed(FailedScrape),
}

/// The net and the two places the run ends in.
struct Pipeline {
    net: Net,
    successes: PlaceRef<SuccessfulScrape>,
    failures: PlaceRef<FailedScrape>,
}

/// A scrape at `at` that never leaves the process: the URL decides what
/// comes back.
fn simulated_scrape_attempt(parameters: &ScrapeParameters, at: SystemTime) -> ScrapedData {
    let data = if parameters.url.starts_with("wrong/page") {
        "Encountered a wrong error"
    } else if parameters.url.starts_with("difficult/page") {
        "Maybe difficult valid data"
    } else {
        "Valid data"
    };
    ScrapedData {
        parameters: parameters.clone(),
        data: data.to_owned(),
        at,
    }
}

/// Anything that mentions trouble is uncertain; the rest is a success.
fn classify_scrape_data(data: &ScrapedData) -> Classified {
    let lower = data.data.to_lowercase();
    if lower.contains("difficult") || lower.contains("wrong") {
        Classified::Uncertain(UncertainScrapeResult {
            parameters: data.parameters.clone(),
            result: data.clone(),
        })
    } else {
        Classified::Successful(SuccessfulScrape {
            parameters: data.parameters.clone(),
            result: data.clone(),
        })
    }
}

/// A "maybe" is rescued; anything else is a definite failure.
fn handle_special_cases(data: &UncertainScrapeResult) -> Resolution {
    if data.result.data.to_lowercase().contains("maybe") {
        Resolution::Successful(SuccessfulScrape {
            parameters: data.parameters.clone(),
            result: data.result.clone(),
        })
    } else {
        Resolution::Failed(FailedScrape {
            parameters: data.parameters.clone(),
            result: data.result.clone(),
            error: String::from("Definite error encountered"),
        })
    }
}

/// `Input Parameters -> Scrape -> Response -> Classify -> {Successes,
/// Uncertain}`, and `Uncertain -> Special Cases -> {Successes, Failures}`,
/// `Scrape` every [`FETCH_EVERY`], on a clock standing still at [`start`].
fn build() -> Result<Pipeline, BuildError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let input = b.place::<ScrapeParameters>("Input Parameters");
    let response = b.place::<ScrapedData>("Response");
    let uncertain = b.place::<UncertainScrapeResult>("Uncertain");
    let failures = b.place::<FailedScrape>("Failures");
    let successes = b.place::<SuccessfulScrape>("Successes");

    b.seed(
        input,
        [
            "valid/page_01",
            "wrong/page_01",
            "difficult/page_01",
            "valid/page_02",
        ]
        .map(|url| ScrapeParameters {
            url: url.to_owned(),
        }),
    );

    b.transition(
        "Scrape",
        (TakeArc::new(input).named("input"), AskFiring),
        (response.named("response"),),
        |parameters: Lent<ScrapeParameters>, firing: FiringInfo| {
            let due = firing.due_at().expect("Scrape is timed");
            (simulated_scrape_attempt(&parameters, due),)
        },
    )
    .timing(Timing::every(FETCH_EVERY));
    b.transition(
        "Classify",
        (TakeArc::new(response).named("response"),),
        (
            successes.named("successes").at_most(1),
            uncertain.named("uncertain").at_most(1),
        ),
        |data: Lent<ScrapedData>| classify_scrape_data(&data),
    );
    b.transition(
        "Special Cases",
        (TakeArc::new(uncertain).named("uncertain"),),
        (
            successes.named("successes").at_most(1),
            failures.named("failures").at_most(1),
        ),
        |data: Lent<UncertainScrapeResult>| handle_special_cases(&data),
    );

    Ok(Pipeline {
        net: b.build()?,
        successes,
        failures,
    })
}

/// One field of every token in a place, oldest first.
fn fields<T: 'static, R>(net: &Net, place: PlaceRef<T>, of: impl Fn(&T) -> R) -> Vec<R> {
    net.tokens(place.id())
        .filter_map(|(_, value)| value.downcast_ref::<T>())
        .map(of)
        .collect()
}

/// The run's limits: to the fourth page's due instant, eight seconds on.
fn until_the_last_page() -> Limits {
    Limits {
        until: Some(start() + 4 * FETCH_EVERY),
        ..Limits::default()
    }
}

/// How far `at` is from [`start`], in whole seconds.
fn seconds(at: SystemTime) -> u64 {
    at.duration_since(start())
        .map_or(0, |since| since.as_secs())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut pipeline = build()?;
    let summary = drivers::run(&mut pipeline.net, Mode::Sequential, until_the_last_page())?;

    println!(
        "{} firings; the clock moved {}s",
        summary.counts.landed,
        seconds(pipeline.net.now())
    );
    println!(
        "successes: {:?}",
        fields(&pipeline.net, pipeline.successes, |s| (
            s.parameters.url.clone(),
            seconds(s.result.at)
        ))
    );
    println!(
        "failures:  {:?}",
        fields(&pipeline.net, pipeline.failures, |f| (
            f.parameters.url.clone(),
            seconds(f.result.at)
        ))
    );
    println!("{}", petritype_dot::dot(&pipeline.net));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Classified, FETCH_EVERY, Resolution, ScrapeParameters};
    use super::{
        build, classify_scrape_data, fields, handle_special_cases, simulated_scrape_attempt, start,
        until_the_last_page,
    };
    use petritype::drivers::{self, Limits, Mode};

    /// Builds the pipeline and runs it to the fourth page's due instant.
    fn run() -> super::Pipeline {
        let mut pipeline = build().expect("the net builds");
        let summary = drivers::run(&mut pipeline.net, Mode::Sequential, until_the_last_page())
            .expect("a bad scrape is data, not a failed firing");
        assert!(summary.quiesced);
        assert_eq!(summary.counts.failed, 0);
        // Four scrapes, four classifications, two special cases.
        assert_eq!(summary.counts.landed, 10);
        assert_eq!(
            pipeline.net.now(),
            start() + 4 * FETCH_EVERY,
            "the run ends at until"
        );
        pipeline
    }

    /// `Scrape` fetches a page every two seconds and no sooner: each is
    /// stamped with the instant its firing was due, two, four, six and
    /// eight seconds on, in the order they were seeded, which is the order
    /// they were taken.
    #[test]
    fn a_page_is_scraped_every_two_seconds_on_the_net_s_clock() {
        let pipeline = run();
        let mut scraped = fields(&pipeline.net, pipeline.successes, |s| {
            (s.result.at, s.parameters.url.clone())
        });
        scraped.extend(fields(&pipeline.net, pipeline.failures, |f| {
            (f.result.at, f.parameters.url.clone())
        }));
        scraped.sort();
        let at = |n: u32| start() + n * FETCH_EVERY;
        assert_eq!(
            scraped,
            [
                (at(1), "valid/page_01".to_owned()),
                (at(2), "wrong/page_01".to_owned()),
                (at(3), "difficult/page_01".to_owned()),
                (at(4), "valid/page_02".to_owned()),
            ]
        );
    }

    /// Without `until`, a run on a clock that stands still ends where the
    /// next page is due, the clock where it was: nothing fetches early.
    #[test]
    fn a_run_with_no_until_fetches_nothing_on_a_clock_that_stands_still() {
        let mut pipeline = build().expect("the net builds");
        let summary = drivers::run(&mut pipeline.net, Mode::Sequential, Limits::default())
            .expect("nothing fails");
        assert_eq!(summary.counts.landed, 0);
        assert_eq!(pipeline.net.now(), start());
        let scrape = pipeline.net.transition_named("Scrape").expect("declared");
        assert_eq!(
            pipeline.net.transition_status(scrape).unwrap().due,
            Some(start() + FETCH_EVERY)
        );
    }

    /// `Scrape`'s box draws its timing as a row under its name.
    #[test]
    fn the_drawing_shows_the_timing() {
        let pipeline = build().expect("the net builds");
        let text = petritype_dot::dot(&pipeline.net);
        assert!(text.contains("Scrape\\nevery 2s"), "{text}");
    }

    /// In the order they arrive: each page is classified, and rescued, at
    /// the instant it is fetched, so the difficult page, fetched third, is
    /// a success before the last page is fetched.
    #[test]
    fn the_clean_pages_and_the_rescued_one_end_in_successes() {
        let pipeline = run();

        assert_eq!(
            fields(&pipeline.net, pipeline.successes, |s| s
                .parameters
                .url
                .clone()),
            ["valid/page_01", "difficult/page_01", "valid/page_02"],
        );
    }

    #[test]
    fn the_erroneous_page_ends_in_failures_with_its_reason() {
        let pipeline = run();

        assert_eq!(
            fields(&pipeline.net, pipeline.failures, |f| f
                .parameters
                .url
                .clone()),
            ["wrong/page_01"],
        );
        let reasons = fields(&pipeline.net, pipeline.failures, |f| f.error.clone());
        assert_eq!(reasons, ["Definite error encountered"]);
    }

    #[test]
    fn nothing_is_left_in_the_middle_of_the_pipeline() {
        let pipeline = run();

        for name in ["Input Parameters", "Response", "Uncertain"] {
            let place = pipeline.net.place_named(name).expect("the place is there");
            assert_eq!(pipeline.net.count(place), 0, "{name} should be empty");
        }
    }

    #[test]
    fn each_branch_of_each_union_is_reachable() {
        let clean = simulated_scrape_attempt(
            &ScrapeParameters {
                url: String::from("valid/page_03"),
            },
            start(),
        );
        assert!(matches!(
            classify_scrape_data(&clean),
            Classified::Successful(_)
        ));

        let odd = simulated_scrape_attempt(
            &ScrapeParameters {
                url: String::from("difficult/page_03"),
            },
            start(),
        );
        let Classified::Uncertain(odd) = classify_scrape_data(&odd) else {
            panic!("a difficult page is uncertain");
        };
        assert!(matches!(
            handle_special_cases(&odd),
            Resolution::Successful(_)
        ));
    }

    #[test]
    fn successes_is_written_from_two_transitions() {
        let pipeline = build().expect("the net builds");
        let text = petritype_dot::dot(&pipeline.net);

        // Classify is t1 and Special Cases t2; Successes is p4.
        assert!(text.contains("  t1 -> p4 ["));
        assert!(text.contains("  t2 -> p4 ["));
    }
}
