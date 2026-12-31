use super::support::{CatalogStub, MarketListings, common, listed, resolver};
use crate::market::{Market, SecurityType};
use crate::stock::{Resolution, ResolveError};
use std::assert_matches;

type Entry = (&'static str, &'static str, SecurityType, bool);

const KOSPI: &[Entry] = &[
    (
        "0000H0",
        "KODEX 인도Nifty미드캡100",
        SecurityType::Etf,
        true,
    ),
    ("000100", "유한양행", SecurityType::Stock, true),
    ("000105", "유한양행우", SecurityType::Stock, false),
    ("001340", "PKC", SecurityType::Stock, true),
    ("001460", "BYC", SecurityType::Stock, true),
    ("005930", "삼성전자", SecurityType::Stock, true),
    ("005935", "삼성전자우", SecurityType::Stock, false),
    ("011810", "STX", SecurityType::Stock, true),
    ("030200", "KT", SecurityType::Stock, true),
    ("036570", "NC", SecurityType::Stock, true),
    ("047810", "한국항공우주", SecurityType::Stock, true),
    ("079160", "CJ CGV", SecurityType::Stock, true),
    ("088260", "이리츠코크렙", SecurityType::Reit, true),
    (
        "088980",
        "맥쿼리인프라",
        SecurityType::InfrastructureFund,
        true,
    ),
    ("261140", "TIGER 우선주", SecurityType::Etf, true),
    ("500023", "신한 콩 선물 ETN(H)", SecurityType::Etn, true),
    (
        "500030",
        "신한 인버스 2X 은 선물 ETN(H)",
        SecurityType::Etn,
        true,
    ),
    ("530120", "삼성 나스닥 100 TR ETN", SecurityType::Etn, true),
    (
        "900140",
        "엘브이엠씨홀딩스",
        SecurityType::ForeignStock,
        true,
    ),
    (
        "950210",
        "프레스티지바이오파마",
        SecurityType::DepositaryReceipt,
        true,
    ),
];
const KOSDAQ: &[Entry] = &[
    ("247540", "에코프로비엠", SecurityType::Stock, true),
    (
        "2475401G",
        "에코프로비엠 18R",
        SecurityType::StockWarrants,
        true,
    ),
];
const NYSE: &[Entry] = &[
    ("BRK.B", "버크셔 해서웨이 B", SecurityType::Stock, true),
    ("CGV", "CGV", SecurityType::Etf, true),
    ("ETN", "이튼", SecurityType::Stock, true),
    ("GME", "게임스탑", SecurityType::Stock, true),
    ("HP", "헬머리치 앤 페인", SecurityType::Stock, true),
    ("HPQ", "HP", SecurityType::Stock, true),
    ("KAI", "카단트", SecurityType::Stock, true),
    ("KT", "KT(ADR)", SecurityType::DepositaryReceipt, true),
    ("NC", "나코 인더스트리스", SecurityType::Stock, true),
    ("O", "리얼티 인컴", SecurityType::Stock, true),
];
const NASDAQ: &[Entry] = &[
    ("NVDL", "NVDL", SecurityType::Etf, true),
    (
        "SKHY",
        "SK하이닉스(ADR)",
        SecurityType::DepositaryReceipt,
        true,
    ),
    ("STX", "씨게이트", SecurityType::Stock, true),
    ("TSLA", "테슬라", SecurityType::Stock, true),
    ("TSLL", "TSLL", SecurityType::Etf, true),
];
const AMEX: &[Entry] = &[
    ("KORU", "KORU", SecurityType::Etf, true),
    ("SOXL", "SOXL", SecurityType::Etf, true),
];
const US_ETC: &[Entry] = &[
    ("CAJPY", "캐논 (ADR)", SecurityType::Stock, true),
    (
        "FATPQ",
        "팻 브랜즈 우선주 B(8.250% 누적)",
        SecurityType::Stock,
        true,
    ),
    (
        "GME.WS",
        "게임스탑 콜 워런트 (2026년 10월 30일 만기)",
        SecurityType::Stock,
        true,
    ),
];

fn listing(market: Market, entries: &[Entry]) -> MarketListings {
    (
        market,
        entries
            .iter()
            .map(|&(symbol, name, kind, common)| listed(symbol, name, kind, common))
            .collect(),
    )
}

fn security_catalog() -> Vec<MarketListings> {
    vec![
        listing(Market::Kospi, KOSPI),
        listing(Market::Kosdaq, KOSDAQ),
        listing(Market::Nyse, NYSE),
        listing(Market::Nasdaq, NASDAQ),
        listing(Market::Amex, AMEX),
        listing(Market::UsEtc, US_ETC),
    ]
}

fn found(result: Result<Resolution, ResolveError>) -> String {
    result.map_or_else(|error| format!("!{error}"), |resolved| resolved.symbol)
}

fn ambiguous(result: Result<Resolution, ResolveError>) -> Vec<String> {
    match result {
        Err(ResolveError::Ambiguous(ambiguous)) => ambiguous
            .candidates
            .into_iter()
            .map(|candidate| candidate.symbol)
            .collect(),
        other => panic!("expected ambiguous result, got {other:?}"),
    }
}

#[tokio::test]
async fn symbols_names_and_security_classes_resolve() {
    let resolver = resolver(&CatalogStub::new(security_catalog()));
    let expected = [
        ("삼성전자 주식", "005930"),
        ("엘브이엠씨홀딩스 (외국주식)", "900140"),
        ("PKC", "001340"),
        ("ＢＹＣ", "001460"),
        ("KT", "KT"),
        ("KT (KOSPI)", "030200"),
        ("KT (NYSE)", "KT"),
        ("HP", "HP"),
        ("CGV", "CGV"),
        ("KAI", "KAI"),
        ("NC", "NC"),
        ("STX (KOSPI)", "011810"),
        ("STX (NASDAQ)", "STX"),
        ("ETN (NYSE)", "ETN"),
        ("BRK/B", "BRK.B"),
        ("BRK-B", "BRK.B"),
        ("BRK B", "BRK.B"),
        ("BRKB", "BRK.B"),
        ("ＢＲＫ．Ｂ", "BRK.B"),
        ("삼성전자 (보통주)", "005930"),
        ("유한양행 (우선주)", "000105"),
        ("삼전(우선주)", "005935"),
        ("ADR 하닉", "SKHY"),
        ("SKHY (ADR)", "SKHY"),
        ("프레스티지바이오파마 (DR)", "950210"),
        ("캐논 ADR US_ETC", "CAJPY"),
        ("코루ETF", "KORU"),
        ("2배 테슬라 ETF", "TSLL"),
        ("테슬라 2X ETF", "TSLL"),
        ("신한 콩 선물 (ETN)", "500023"),
        ("TIGER 우선주 (KOSPI)", "261140"),
        ("TIGER 우선주 (ETF)", "261140"),
        ("삼성 나스닥 100 TR ETN (KOSPI)", "530120"),
        ("이리츠코크렙 (리츠)", "088260"),
        ("맥쿼리 (인프라펀드)", "088980"),
        ("에코프로비엠 (신주인수권)", "2475401G"),
        ("게임스탑 (워런트)", "GME.WS"),
        ("팻 브랜즈 (우선주)", "FATPQ"),
    ];
    for (query, symbol) in expected {
        assert_eq!(found(resolver.resolve(query).await), symbol, "{query}");
    }
}

#[tokio::test]
async fn incompatible_security_filters_find_nothing() {
    let resolver = resolver(&CatalogStub::new(security_catalog()));
    let queries = [
        "이튼 (ETN)",
        "삼성전자ADR",
        "프레스티지바이오파마(ADR)",
        "코루(보통주)",
        "코루(우선주)",
        "FATPQ(보통주)",
        "TIGER 우선주(우선주)",
        "SKHY(ADR)(ETF)",
    ];
    for query in queries {
        assert_matches!(
            resolver.resolve(query).await,
            Err(ResolveError::NotFound),
            "{query}"
        );
    }
}

#[tokio::test]
async fn qualified_name_and_symbol_collisions_stay_ambiguous() {
    let resolver = resolver(&CatalogStub::new(security_catalog()));
    assert_eq!(
        ambiguous(resolver.resolve("HP (NYSE)").await),
        ["HP", "HPQ"]
    );
}

fn semiconductor_catalog() -> Vec<MarketListings> {
    vec![
        (
            Market::Kospi,
            vec![
                common("000660", "SK하이닉스"),
                common("123450", "가상반도체"),
                listed("123451", "가상반도체우", SecurityType::Stock, false),
                common("123452", "가상반도체 2X"),
                common("123453", "가상반도체 -2X"),
            ],
        ),
        (
            Market::Nasdaq,
            vec![
                listed(
                    "SKHY",
                    "SK하이닉스 (ADR)",
                    SecurityType::DepositaryReceipt,
                    true,
                ),
                listed(
                    "NEWADR",
                    "신규반도체",
                    SecurityType::DepositaryReceipt,
                    true,
                ),
                common("ACME", "Acme Corporation"),
            ],
        ),
    ]
}

#[tokio::test]
async fn qualified_and_partial_names_resolve() {
    let resolver = resolver(&CatalogStub::new(semiconductor_catalog()));
    let expected = [
        ("하이닉스(ADR)", "SKHY"),
        ("Acme Corp", "ACME"),
        ("하이닉스 [adr]", "SKHY"),
        ("SK 하이닉스（AdR）", "SKHY"),
        ("신규반도체(ADR)", "NEWADR"),
        ("하이닉스", "000660"),
        ("가상반도체", "123450"),
        ("상반도체우", "123451"),
        ("가상반도체 (2X)", "123452"),
        ("가상반도체 [-2X]", "123453"),
    ];
    for (query, symbol) in expected {
        assert_eq!(found(resolver.resolve(query).await), symbol, "{query}");
    }
}

#[tokio::test]
async fn unmatched_names_find_nothing_and_shared_terms_stay_ambiguous() {
    let stub = CatalogStub::new(semiconductor_catalog());
    let resolver = resolver(&stub);
    for query in [
        "가상반도체ADR",
        "하이닉스(GDR)",
        "반",
        "（）",
        "존재하지않음",
    ] {
        assert_matches!(
            resolver.resolve(query).await,
            Err(ResolveError::NotFound),
            "{query}"
        );
    }
    let candidates = ambiguous(resolver.resolve("반도체").await);
    assert_eq!(candidates.len(), 5);
    assert_eq!(
        (candidates[0].as_str(), candidates[4].as_str()),
        ("123450", "NEWADR")
    );
    assert_eq!(stub.calls(), 7);
}

#[tokio::test]
async fn bracket_normalization_keeps_ambiguity() {
    let stub = CatalogStub::new(vec![
        (Market::Nasdaq, vec![common("FIRST", "동일종목 (ADR)")]),
        (Market::Nyse, vec![common("SECOND", "동일종목 ADR")]),
    ]);
    assert_eq!(
        ambiguous(resolver(&stub).resolve("동일종목[ADR]").await).len(),
        2
    );
}

#[tokio::test]
async fn leverage_signs_and_symbol_separators_stay_distinct() {
    let stub = CatalogStub::new(vec![(
        Market::Amex,
        vec![
            listed("UP2", "샘플 2X", SecurityType::Etf, true),
            listed("DOWN2", "샘플 -2X", SecurityType::Etf, true),
            listed("UP12", "샘플 12X", SecurityType::ForeignEtf, true),
            common("AA.B", "첫째 주식"),
            common("AA-B", "둘째 주식"),
        ],
    )]);
    let resolver = resolver(&stub);
    for (query, symbol) in [
        ("2배 샘플 ETF", "UP2"),
        ("샘플 −2배 ETF", "DOWN2"),
        ("12X 샘플 ETF", "UP12"),
        ("AA.B", "AA.B"),
        ("AA-B", "AA-B"),
    ] {
        assert_eq!(found(resolver.resolve(query).await), symbol, "{query}");
    }
    assert_eq!(ambiguous(resolver.resolve("AA B").await).len(), 2);
}

#[tokio::test]
async fn symbol_like_input_checks_the_catalog_before_aliases() {
    let stub = CatalogStub::new(Vec::new());
    let resolved = resolver(&stub)
        .resolve("a P p L e")
        .await
        .expect("alias resolves after catalog miss");
    assert_eq!(resolved.symbol, "AAPL");
    assert_eq!(stub.calls(), 7);
}

#[tokio::test]
async fn embedded_leverage_mismatches_and_name_suffixes_find_nothing() {
    let stub = CatalogStub::new(vec![
        (
            Market::Amex,
            vec![
                listed("NEGATIVE", "-2X 신제품", SecurityType::Etf, true),
                listed("TWELVE", "12X 신제품", SecurityType::Etf, true),
                listed("MIXED", "-2X 신제품 2X 채권", SecurityType::Etf, true),
            ],
        ),
        (
            Market::Nasdaq,
            vec![
                common("QTEST", "QUADR"),
                common("FTEST", "FOOETF"),
                common("EXPLICIT", "Example (ADR)"),
            ],
        ),
    ]);
    let resolver = resolver(&stub);
    for query in [
        "2배신제품 ETF",
        "2X신제품 ETF",
        "QUADR (ADR)",
        "FOOETF (ETF)",
    ] {
        assert_matches!(
            resolver.resolve(query).await,
            Err(ResolveError::NotFound),
            "{query}"
        );
    }
    let explicit = resolver
        .resolve("Example (ADR) (NASDAQ)")
        .await
        .expect("explicit ADR name resolves");
    assert_eq!(explicit.symbol, "EXPLICIT");
}
