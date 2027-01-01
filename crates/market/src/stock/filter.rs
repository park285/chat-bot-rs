use super::normalize::{is_separator, normalize_name, normalize_text, normalized_search_key};
use crate::market::{Market, SecurityType};
use std::sync::LazyLock;

use regex::{Captures, Regex};

static FILTER_GROUP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[(\[]([^()\[\]]+)[)\]]").expect("stock filter group pattern compiles")
});

const TYPE_SUFFIXES: [&str; 6] = ["우선주", "보통주", "adr", "etf", "etn", "reit"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Product {
    Adr,
    Dr,
    Etf,
    Etn,
    Reit,
    InfrastructureFund,
    Warrant,
    ForeignStock,
}

impl Product {
    pub(super) const fn security_types(self) -> &'static [SecurityType] {
        match self {
            Self::Adr | Self::Dr => &[SecurityType::DepositaryReceipt],
            Self::Etf => &[SecurityType::Etf, SecurityType::ForeignEtf],
            Self::Etn => &[SecurityType::Etn],
            Self::Reit => &[SecurityType::Reit],
            Self::InfrastructureFund => &[SecurityType::InfrastructureFund],
            Self::Warrant => &[SecurityType::StockWarrants],
            Self::ForeignStock => &[SecurityType::ForeignStock],
        }
    }

    pub(super) const fn name_labels(self) -> &'static [Self] {
        match self {
            Self::Adr => &[Self::Adr],
            Self::Dr => &[Self::Adr, Self::Dr],
            Self::Etf => &[Self::Etf],
            Self::Etn => &[Self::Etn],
            Self::Reit => &[Self::Reit],
            Self::InfrastructureFund => &[Self::InfrastructureFund],
            Self::Warrant => &[Self::Warrant],
            Self::ForeignStock => &[],
        }
    }

    pub(super) const fn us_only(self) -> bool {
        matches!(self, Self::Adr)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Filter {
    Product(Product),
    Equity,
    Common,
    Preferred,
    Market(Market),
}

impl Filter {
    pub(super) fn from_word(word: &str) -> Option<Self> {
        Some(match word {
            "adr" => Self::Product(Product::Adr),
            "dr" | "예탁증서" => Self::Product(Product::Dr),
            "etf" => Self::Product(Product::Etf),
            "etn" => Self::Product(Product::Etn),
            "reit" | "리츠" => Self::Product(Product::Reit),
            "인프라펀드" => Self::Product(Product::InfrastructureFund),
            "워런트" | "신주인수권" => Self::Product(Product::Warrant),
            "외국주식" => Self::Product(Product::ForeignStock),
            "주식" => Self::Equity,
            "보통주" => Self::Common,
            "우선주" => Self::Preferred,
            "kospi" | "코스피" => Self::Market(Market::Kospi),
            "kosdaq" | "코스닥" => Self::Market(Market::Kosdaq),
            "nasdaq" | "나스닥" => Self::Market(Market::Nasdaq),
            "nyse" => Self::Market(Market::Nyse),
            "amex" => Self::Market(Market::Amex),
            "kr_etc" => Self::Market(Market::KrEtc),
            "us_etc" => Self::Market(Market::UsEtc),
            _ => return None,
        })
    }

    const fn is_market(self) -> bool {
        matches!(self, Self::Market(_))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SearchQuery {
    pub(super) name: String,
    pub(super) terms: Vec<String>,
    pub(super) filters: Vec<Filter>,
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_separator).filter(|word| !word.is_empty())
}

pub(super) fn explicit_name_filters(name: &str, symbol: &str) -> Vec<Filter> {
    if normalize_name(name) == normalize_name(symbol) {
        return Vec::new();
    }
    words(&normalize_text(name))
        .filter_map(Filter::from_word)
        .collect()
}

pub(super) fn bracketed(normalized: &str) -> Option<SearchQuery> {
    let mut filters = Vec::new();
    let name =
        FILTER_GROUP.replace_all(normalized, |group: &Captures<'_>| {
            match Filter::from_word(group[1].trim()) {
                Some(filter) => {
                    filters.push(filter);
                    String::new()
                }
                None => group[0].to_owned(),
            }
        });
    (!filters.is_empty()).then(|| SearchQuery {
        name: normalized_search_key(name.into_owned()),
        terms: Vec::new(),
        filters,
    })
}

pub(super) fn parse(normalized: &str) -> SearchQuery {
    let mut result = SearchQuery::default();
    let mut first_non_market = None;
    for word in words(normalized) {
        if let Some(filter) = Filter::from_word(word) {
            if first_non_market.is_none() && !filter.is_market() {
                first_non_market = Some((result.filters.len(), word));
            }
            result.filters.push(filter);
        } else {
            result.terms.push(normalized_search_key(word.to_owned()));
        }
    }
    if result.terms.is_empty()
        && let Some((index, word)) = first_non_market
    {
        result.terms.push(normalized_search_key(word.to_owned()));
        result.filters.remove(index);
    }
    strip_type_suffix(&mut result);
    result.name = result.terms.concat();
    result
}

fn strip_type_suffix(query: &mut SearchQuery) {
    let Some(last) = query.terms.last_mut() else {
        return;
    };
    for suffix in TYPE_SUFFIXES {
        if let Some(base) = last.strip_suffix(suffix)
            && !base.is_empty()
            && let Some(filter) = Filter::from_word(suffix)
        {
            last.truncate(base.len());
            query.filters.push(filter);
            return;
        }
    }
}
