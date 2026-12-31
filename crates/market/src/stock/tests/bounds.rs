use std::assert_matches;
use std::time::{Duration, Instant};

use super::support::{CatalogStub, MarketListings, common, resolver};
use crate::market::Market;
use crate::stock::normalize::Key;
use crate::stock::{MAX_AMBIGUOUS_CANDIDATES, ResolveError};

const ALPHABET: [&str; 9] = ["1", "2", ".", "x", "배", "+", "-", "a", "2x"];
const ENTRIES_PER_MARKET: usize = 1_500;
const QUERY_BUDGET: Duration = Duration::from_secs(1);
const LONG_NAME_FACTORS: usize = 20_000;
const TERM_BUDGET: Duration = Duration::from_millis(500);

struct Xorshift(u64);

impl Xorshift {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(bound).expect("bound fits u64"))
            .expect("index fits usize")
    }

    fn text(&mut self, max_parts: usize) -> String {
        let parts = 1 + self.below(max_parts);
        (0..parts)
            .map(|_| ALPHABET[self.below(ALPHABET.len())])
            .collect()
    }
}

fn occurrence_scan(name: &str, term: &str) -> bool {
    let name_factors: Vec<_> = Key::new(name.to_owned()).factors().to_vec();
    let term_factors: Vec<_> = Key::new(term.to_owned()).factors().to_vec();
    (0..name.len())
        .filter(|start| name.as_bytes()[*start..].starts_with(term.as_bytes()))
        .any(|start| {
            term_factors
                .iter()
                .all(|factor| name_factors.contains(&(start + factor.start..start + factor.end)))
        })
}

#[test]
fn leverage_term_matching_agrees_with_the_occurrence_scan() {
    let mut random = Xorshift(0x9e37_79b9_7f4a_7c15);
    let mut matched = 0;
    for _ in 0..20_000 {
        let name = random.text(24);
        let term = random.text(6);
        let expected = occurrence_scan(&name, &term);
        let key = Key::new(name.clone());
        assert_eq!(
            key.contains_term(&Key::new(term.clone())),
            expected,
            "{name:?} contains {term:?}"
        );
        matched += usize::from(expected);
    }
    assert!(matched > 1_000, "only {matched} generated pairs matched");
}

#[test]
fn leverage_term_matching_is_linear_in_name_factors() {
    let name = Key::new("12x".repeat(LONG_NAME_FACTORS));
    let shifted = Key::new("2x12x1".to_owned());
    let aligned = Key::new("12x12x1".to_owned());
    let started = Instant::now();
    let found = (name.contains_term(&shifted), name.contains_term(&aligned));
    let elapsed = started.elapsed();
    assert_eq!(found, (false, true));
    assert!(
        elapsed < TERM_BUDGET,
        "matching against {LONG_NAME_FACTORS} factors took {elapsed:?}"
    );
}

fn adversarial_catalog() -> Vec<MarketListings> {
    let dense: String = "12x".repeat(66);
    let doubled: String = "2x".repeat(100);
    [
        Market::Kospi,
        Market::Kosdaq,
        Market::KrEtc,
        Market::Nyse,
        Market::Nasdaq,
        Market::Amex,
        Market::UsEtc,
    ]
    .into_iter()
    .enumerate()
    .map(|(slot, market)| {
        let stocks = (0..ENTRIES_PER_MARKET)
            .map(|index| {
                let name = if index % 2 == 0 { &dense } else { &doubled };
                common(&format!("S{slot}{index:X}"), name)
            })
            .collect();
        (market, stocks)
    })
    .collect()
}

#[tokio::test]
async fn adversarial_catalog_queries_stay_within_budget() {
    let stub = CatalogStub::new(adversarial_catalog());
    let resolver = resolver(&stub);
    assert_matches!(resolver.resolve("zz").await, Err(ResolveError::NotFound));
    let started = Instant::now();
    for query in ["2x2y", "2x12x1", "가나"] {
        assert_matches!(
            resolver.resolve(query).await,
            Err(ResolveError::NotFound),
            "{query}"
        );
    }
    let shared = ENTRIES_PER_MARKET / 2 * 7;
    for query in ["12x", "2x 2x"] {
        let Err(ResolveError::Ambiguous(every)) = resolver.resolve(query).await else {
            panic!("{query} is shared by half of the catalog");
        };
        assert_eq!(every.total, shared, "{query}");
        assert_eq!(every.candidates.len(), MAX_AMBIGUOUS_CANDIDATES, "{query}");
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < QUERY_BUDGET,
        "five adversarial queries took {elapsed:?}"
    );
}
