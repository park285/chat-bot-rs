use std::collections::HashMap;

use super::Resolution;
use super::aliases::{Aliases, unique};
use super::data::Listing;
use super::filter::{Filter, Product, SearchQuery, bracketed, explicit_name_filters, parse};
use super::normalize::{
    Key, MAX_SYMBOL_BYTES, is_symbol, normalize_name, search_key, symbol_variant_key,
};
use crate::market::{Market, SecurityType};

pub(super) const MAX_CATALOG_NAME_CHARS: usize = 200;

#[derive(Debug)]
struct Entry {
    resolution: Resolution,
    security_type: Option<SecurityType>,
    common_share: bool,
    name_filters: Vec<Filter>,
    names: Vec<Key>,
}

#[derive(Debug, Default)]
pub(super) struct Catalog {
    entries: Vec<Entry>,
    by_name: HashMap<String, Vec<usize>>,
    by_symbol: HashMap<String, Vec<usize>>,
    by_symbol_variant: HashMap<String, Vec<usize>>,
}

impl Catalog {
    pub(super) fn add(&mut self, item: &Listing, market: Market, aliases: &Aliases) {
        let name = item.name.trim();
        let symbol = item.symbol.trim().to_ascii_uppercase();
        if name.is_empty()
            || name.chars().nth(MAX_CATALOG_NAME_CHARS).is_some()
            || !is_symbol(&symbol)
            || symbol.len() > MAX_SYMBOL_BYTES
        {
            return;
        }
        let mut names: Vec<String> = std::iter::once(search_key(name))
            .chain(aliases.names_for(&symbol).iter().cloned())
            .collect();
        names.sort_unstable();
        names.dedup();
        let index = self.entries.len();
        for key in &names {
            self.by_name.entry(key.clone()).or_default().push(index);
        }
        self.by_symbol
            .entry(normalize_name(&symbol))
            .or_default()
            .push(index);
        if symbol.contains(['.', '-']) {
            self.by_symbol_variant
                .entry(symbol_variant_key(&symbol))
                .or_default()
                .push(index);
        }
        self.entries.push(Entry {
            name_filters: explicit_name_filters(name, &symbol),
            resolution: Resolution {
                symbol,
                name: name.to_owned(),
                market,
            },
            security_type: item.security_type.known(),
            common_share: item.is_common_share,
            names: names.into_iter().map(Key::new).collect(),
        });
    }

    pub(super) fn search<'a>(&'a self, query: &str, aliases: &'a Aliases) -> Vec<&'a Resolution> {
        let exact = self.select(self.by_symbol.get(&normalize_name(query)), &[]);
        if !exact.is_empty() {
            return exact;
        }
        let key = search_key(query);
        let by_alias = aliases.by_name(&key);
        if !by_alias.is_empty() {
            return by_alias.iter().collect();
        }
        let named = self.select(self.by_name.get(&key), &[]);
        if !named.is_empty() {
            return named;
        }
        let grouped = bracketed(query);
        if !grouped.filters.is_empty() {
            let qualified = self.qualified(&grouped);
            if !qualified.is_empty() {
                return qualified;
            }
        }
        self.search_parsed(&parse(query), aliases)
    }

    fn search_parsed(&self, parsed: &SearchQuery, aliases: &Aliases) -> Vec<&Resolution> {
        if parsed.name.is_empty() {
            return Vec::new();
        }
        let qualified = self.qualified(parsed);
        if !qualified.is_empty() {
            return qualified;
        }
        let variant = symbol_variant_key(&parsed.name);
        if is_symbol(&variant) {
            let variants = self.select(self.by_symbol_variant.get(&variant), &parsed.filters);
            if !variants.is_empty() {
                return variants;
            }
        }
        let mut characters = parsed.name.chars();
        if characters.next().is_some() && characters.next().is_none() && parsed.filters.is_empty() {
            return Vec::new();
        }
        self.scan(parsed, aliases.by_name(&parsed.name))
    }

    fn scan(&self, parsed: &SearchQuery, aliased: &[Resolution]) -> Vec<&Resolution> {
        let alternatives: Vec<Vec<Key>> =
            std::iter::once(parsed.terms.iter().cloned().map(Key::new).collect())
                .chain(
                    aliased
                        .iter()
                        .map(|alias| vec![Key::new(search_key(&alias.name))]),
                )
                .collect();
        let candidates = self
            .entries
            .iter()
            .filter(|entry| {
                entry.matches_filters(&parsed.filters) && entry.matches_names(&alternatives)
            })
            .map(|entry| &entry.resolution)
            .collect();
        unique(candidates)
    }

    fn qualified(&self, query: &SearchQuery) -> Vec<&Resolution> {
        let mut candidates = self.select(self.by_symbol.get(&query.name), &query.filters);
        candidates.extend(self.select(self.by_name.get(&query.name), &query.filters));
        unique(candidates)
    }

    fn select(&self, indices: Option<&Vec<usize>>, filters: &[Filter]) -> Vec<&Resolution> {
        let candidates = indices
            .into_iter()
            .flatten()
            .filter_map(|index| self.entries.get(*index))
            .filter(|entry| entry.matches_filters(filters))
            .map(|entry| &entry.resolution)
            .collect();
        unique(candidates)
    }
}

impl Entry {
    fn matches_names(&self, alternatives: &[Vec<Key>]) -> bool {
        alternatives.iter().any(|terms| {
            !terms.is_empty()
                && self
                    .names
                    .iter()
                    .any(|name| terms.iter().all(|term| name.contains_term(term)))
        })
    }

    fn matches_filters(&self, filters: &[Filter]) -> bool {
        filters.iter().all(|filter| self.matches(*filter))
    }

    fn matches(&self, filter: Filter) -> bool {
        match filter {
            Filter::Product(product) => self.is_product(product),
            Filter::Equity => self.is_equity_share(),
            Filter::Common => self.matches_share_class(false),
            Filter::Preferred => self.matches_share_class(true),
            Filter::Market(market) => self.resolution.market == market,
        }
    }

    fn is_product(&self, product: Product) -> bool {
        let typed = self
            .security_type
            .is_some_and(|kind| product.security_types().contains(&kind));
        let labeled = product
            .name_labels()
            .iter()
            .any(|label| self.name_filters.contains(&Filter::Product(*label)));
        (typed || labeled) && (!product.us_only() || self.resolution.market.is_us())
    }

    fn matches_share_class(&self, preferred: bool) -> bool {
        if !self.is_equity_share() {
            return false;
        }
        let named_preferred = self.name_filters.contains(&Filter::Preferred);
        let named_common = self.name_filters.contains(&Filter::Common);
        if named_preferred || named_common {
            return named_preferred != named_common && named_preferred == preferred;
        }
        self.common_share != preferred
    }

    fn is_equity_share(&self) -> bool {
        if [Product::Etf, Product::Etn, Product::Warrant]
            .into_iter()
            .any(|product| self.is_product(product))
        {
            return false;
        }
        matches!(
            self.security_type,
            Some(
                SecurityType::Stock
                    | SecurityType::ForeignStock
                    | SecurityType::DepositaryReceipt
                    | SecurityType::Reit
                    | SecurityType::InfrastructureFund
            )
        )
    }
}
