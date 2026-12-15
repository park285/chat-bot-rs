use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinSet;

use super::support::{CatalogStub, common, resolver};
use crate::bot::stock::{
    CatalogFailure, Failure, GenerateError, MAX_CATALOG_ENTRIES, QueryError, Resolution,
    ResolveError, SnapshotError, validate_query,
};
use crate::market::Market;
use crate::platform::errorchain::Chain;

const CATALOG_MARKETS: usize = 7;

fn resolution(symbol: &str, name: &str, market: Market) -> Resolution {
    Resolution {
        symbol: symbol.to_owned(),
        name: name.to_owned(),
        market,
    }
}

fn candidates(result: Result<Resolution, ResolveError>) -> Vec<Resolution> {
    match result {
        Err(ResolveError::Ambiguous(ambiguous)) => ambiguous.candidates,
        other => panic!("expected ambiguous result, got {other:?}"),
    }
}

#[tokio::test]
async fn alias_symbols_resolve_without_loading_the_catalog() {
    let stub = CatalogStub::new(Vec::new());
    let resolver = resolver(&stub);
    let iren = resolver
        .resolve(" i r e n ")
        .await
        .expect("alias symbol resolves");
    assert_eq!(iren.symbol, "IREN");
    assert_eq!(
        resolver
            .resolve("GS")
            .await
            .expect("symbol beats alias name")
            .symbol,
        "GS"
    );
    let gs = resolver
        .resolve("지 에 스")
        .await
        .expect("alias name resolves");
    assert_eq!(gs, resolution("078930", "GS", Market::Kospi));
    assert_eq!(stub.calls(), 0);
}

#[tokio::test]
async fn alias_rulepack_answers_before_the_catalog() {
    let stub = CatalogStub::new(Vec::new());
    let resolver = resolver(&stub);
    let expected = [
        ("하이닉스", "000660", "SK하이닉스", Market::Kospi),
        ("s K 하 닉", "000660", "SK하이닉스", Market::Kospi),
        ("삼전", "005930", "삼성전자", Market::Kospi),
        ("대한통운", "000120", "CJ대한통운", Market::Kospi),
        ("펄업", "263750", "펄어비스", Market::Kosdaq),
        ("이라", "293490", "카카오게임즈", Market::Kosdaq),
        (
            "tiger 미국s&p500",
            "360750",
            "TIGER 미국S&P500",
            Market::Kospi,
        ),
        ("곱 버스", "252670", "KODEX 200선물인버스2X", Market::Kospi),
        ("에코프로 b m", "247540", "에코프로비엠", Market::Kosdaq),
        ("마소", "MSFT", "Microsoft", Market::Nasdaq),
        ("아이온 큐", "IONQ", "IonQ", Market::Nyse),
        (
            "속 슬",
            "SOXL",
            "Direxion Daily Semiconductor Bull 3X Shares",
            Market::Amex,
        ),
        (
            "코루",
            "KORU",
            "Direxion Daily MSCI South Korea Bull 3X Shares",
            Market::Amex,
        ),
        (
            "다이아",
            "DIA",
            "SPDR Dow Jones Industrial Average ETF Trust",
            Market::Amex,
        ),
        (
            "티슬라",
            "TSLL",
            "Direxion Daily TSLA Bull 2X Shares",
            Market::Nasdaq,
        ),
    ];
    for (query, symbol, name, market) in expected {
        let found = resolver.resolve(query).await.expect(query);
        assert_eq!(found, resolution(symbol, name, market), "{query}");
    }
    assert_eq!(stub.calls(), 0);
}

#[tokio::test]
async fn ambiguous_aliases_list_sorted_candidates() {
    let stub = CatalogStub::new(Vec::new());
    let resolver = resolver(&stub);
    assert_eq!(
        candidates(resolver.resolve("미국 s&p 500").await),
        [
            resolution("360200", "ACE 미국S&P500", Market::Kospi),
            resolution("360750", "TIGER 미국S&P500", Market::Kospi),
            resolution("379780", "RISE 미국S&P500", Market::Kospi),
            resolution("379800", "KODEX 미국S&P500", Market::Kospi),
        ]
    );
    assert_eq!(
        candidates(resolver.resolve("구글").await),
        [
            resolution("GOOG", "Alphabet Class C", Market::Nasdaq),
            resolution("GOOGL", "Alphabet Class A", Market::Nasdaq),
        ]
    );
    assert_eq!(stub.calls(), 0);
}

#[tokio::test]
async fn catalog_names_resolve_and_the_catalog_is_cached() {
    let stub = CatalogStub::new(vec![
        (
            Market::Kospi,
            vec![
                common("123456", "카탈로그 국내 종목"),
                common("402340", "SK스퀘어"),
            ],
        ),
        (Market::Nasdaq, vec![common("ZZZX", "카탈로그 미국 종목")]),
    ]);
    let resolver = resolver(&stub);
    let korean = resolver
        .resolve("카탈로그 국내 종목")
        .await
        .expect("korean name");
    assert_eq!(
        korean,
        resolution("123456", "카탈로그 국내 종목", Market::Kospi)
    );
    let us = resolver
        .resolve("카탈로그 미국 종목")
        .await
        .expect("us name");
    assert_eq!(us, resolution("ZZZX", "카탈로그 미국 종목", Market::Nasdaq));
    let spaced = resolver
        .resolve("s K 스 퀘 어")
        .await
        .expect("case and spaces are ignored");
    assert_eq!(spaced.symbol, "402340");
    assert_eq!(stub.calls(), CATALOG_MARKETS);
}

#[tokio::test]
async fn duplicate_catalog_names_are_ambiguous_in_market_order() {
    let stub = CatalogStub::new(vec![
        (Market::Nasdaq, vec![common("ZZZ", "중복")]),
        (Market::Kospi, vec![common("000001", "중복")]),
    ]);
    assert_eq!(
        candidates(resolver(&stub).resolve("중복").await),
        [
            resolution("000001", "중복", Market::Kospi),
            resolution("ZZZ", "중복", Market::Nasdaq)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn failed_market_never_publishes_a_partial_catalog() {
    let stub = CatalogStub::new(Vec::new());
    stub.fail(Some(Market::KrEtc));
    let resolver = resolver(&stub);
    let error = resolver
        .resolve("없는종목")
        .await
        .expect_err("catalog load fails");
    assert!(
        Chain(&error)
            .to_string()
            .contains("load KR_ETC stock catalog"),
        "{error}"
    );
    stub.fail(None);
    tokio::time::advance(Duration::from_secs(1)).await;
    let retried = resolver.resolve("없는종목").await;
    assert!(
        matches!(retried, Err(ResolveError::NotFound)),
        "{retried:?}"
    );
    assert_eq!(stub.calls(), 3 + CATALOG_MARKETS);
}

#[tokio::test]
async fn concurrent_first_loads_share_one_catalog_fetch() {
    let stub = CatalogStub::new(vec![(
        Market::Kospi,
        vec![common("123456", "동시 카탈로그 종목")],
    )]);
    let resolver = Arc::new(resolver(&stub));
    let mut lookups = JoinSet::new();
    for _ in 0..20 {
        let resolver = Arc::clone(&resolver);
        lookups.spawn(async move {
            resolver
                .resolve("동시 카탈로그 종목")
                .await
                .map(|found| found.symbol)
        });
    }
    while let Some(resolved) = lookups.join_next().await {
        assert_eq!(
            resolved
                .expect("lookup task completes")
                .expect("shared load succeeds"),
            "123456"
        );
    }
    assert_eq!(stub.calls(), CATALOG_MARKETS);
}

#[tokio::test(start_paused = true)]
async fn failed_load_is_shared_and_gates_retries_for_the_cooldown() {
    let stub = CatalogStub::new(Vec::new());
    stub.fail(Some(Market::Kospi));
    let resolver = resolver(&stub);
    let (first, second) = tokio::join!(resolver.resolve("없는종목"), resolver.resolve("없는종목"));
    let (Err(ResolveError::Catalog(first)), Err(ResolveError::Catalog(second))) = (first, second)
    else {
        panic!("both lookups report the catalog failure");
    };
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(stub.calls(), 1);
    assert!(matches!(
        resolver.resolve("없는종목").await,
        Err(ResolveError::Catalog(_))
    ));
    assert_eq!(stub.calls(), 1);
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(matches!(
        resolver.resolve("없는종목").await,
        Err(ResolveError::Catalog(_))
    ));
    assert_eq!(stub.calls(), 2);
}

#[tokio::test(start_paused = true)]
async fn expired_catalog_is_not_served_stale_after_a_failed_refresh() {
    let stub = CatalogStub::new(vec![(
        Market::Kospi,
        vec![common("123456", "만료 카탈로그 종목")],
    )]);
    let resolver = resolver(&stub);
    resolver
        .resolve("만료 카탈로그 종목")
        .await
        .expect("first load succeeds");
    tokio::time::advance(Duration::from_hours(24)).await;
    stub.fail(Some(Market::Kospi));
    let refreshed = resolver.resolve("만료 카탈로그 종목").await;
    assert!(
        matches!(refreshed, Err(ResolveError::Catalog(_))),
        "{refreshed:?}"
    );
}

#[test]
fn queries_are_bounded_by_characters_and_symbol_bytes() {
    assert_eq!(validate_query(&"가".repeat(80)), Ok(()));
    assert_eq!(validate_query(&"가".repeat(81)), Err(QueryError::TooLong));
    assert_eq!(validate_query(&"A".repeat(32)), Ok(()));
    assert_eq!(validate_query(&"A".repeat(33)), Err(QueryError::TooLong));
    assert_eq!(validate_query(&"A ".repeat(33)), Err(QueryError::TooLong));
    assert_eq!(
        validate_query("Long Company Name With More Than Thirty Two Letters"),
        Ok(())
    );
    assert_eq!(validate_query(" \t "), Err(QueryError::Empty));
}

#[tokio::test]
async fn oversized_catalog_is_rejected_as_unavailable() {
    let per_market = MAX_CATALOG_ENTRIES / CATALOG_MARKETS + 1;
    let listing = |market: Market, prefix: char| {
        let stocks = (0..per_market)
            .map(|index| common(&format!("{prefix}{index}"), &format!("종목 {index}")))
            .collect();
        (market, stocks)
    };
    let markets = [
        (Market::Kospi, 'A'),
        (Market::Kosdaq, 'B'),
        (Market::KrEtc, 'C'),
        (Market::Nyse, 'D'),
        (Market::Nasdaq, 'E'),
        (Market::Amex, 'F'),
        (Market::UsEtc, 'G'),
    ];
    let stub = CatalogStub::new(
        markets
            .into_iter()
            .map(|(market, prefix)| listing(market, prefix))
            .collect(),
    );
    let error = resolver(&stub)
        .resolve("없는종목")
        .await
        .expect_err("catalog exceeds the entry cap");
    let ResolveError::Catalog(catalog) = &error else {
        panic!("expected catalog error, got {error:?}");
    };
    assert!(matches!(catalog.failure, CatalogFailure::TooLarge));
    assert_eq!(catalog.market, Market::UsEtc);
    let generated = GenerateError::Snapshot(SnapshotError::Resolve(error));
    assert_eq!(generated.failure(), Failure::Unavailable);
}
