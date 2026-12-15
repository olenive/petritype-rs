//! The DESIGN §4.5 web-scrape shape: a routed enum, whose variants pick the
//! output place by the type they carry rather than by position.

use petritype::{Lent, NetBuilder, Routed, TakeArc};

#[derive(Debug, Clone)]
struct ScrapedData(String);

#[derive(Debug, Clone)]
struct SuccessfulScrape(String);

#[derive(Debug, Clone)]
struct UncertainScrapeResult(String);

#[derive(Routed)]
enum Outcome {
    Ok(SuccessfulScrape),
    Unsure(UncertainScrapeResult),
    Nothing,
}

fn main() {
    let mut b = NetBuilder::new();
    let scraped = b.place::<ScrapedData>("Scraped");
    let successes = b.place::<SuccessfulScrape>("Successes");
    let uncertain = b.place::<UncertainScrapeResult>("Uncertain");

    // Declared in neither the variants' order nor any other: routed outputs
    // are a set, and a `Vec` of them is a batch.
    b.transition(
        "Interpret",
        (TakeArc::new(scraped).named("scraped"),),
        (uncertain.named("uncertain").at_most(1), successes.named("successes").at_most(1)),
        |data: Lent<ScrapedData>| {
            if data.0.is_empty() {
                Outcome::Nothing
            } else if data.0.contains('?') {
                Outcome::Unsure(UncertainScrapeResult(data.0.clone()))
            } else {
                Outcome::Ok(SuccessfulScrape(data.0.clone()))
            }
        },
    );

    b.transition(
        "Interpret many",
        (TakeArc::new(scraped).named("scraped"),),
        (successes.named("successes").at_most_any(), uncertain.named("uncertain").at_most_any()),
        |data: Lent<ScrapedData>| vec![Outcome::Ok(SuccessfulScrape(data.0.clone()))],
    );

    let net = b.build().unwrap();
    assert_eq!(net.transitions().count(), 2);
}
