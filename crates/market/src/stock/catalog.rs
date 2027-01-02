use std::collections::HashMap;

use super::aliases::{Aliases, unique};
use super::data::{Listing, Resolution};
use super::filter::{Filter, Product, SearchQuery, bracketed, explicit_name_filters, parse};
use super::normalize::{
    Key, MAX_SYMBOL_BYTES, is_symbol, normalize_name, normalize_text, normalized_search_key,
    search_key, symbol_variant_key,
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
        let normalized = normalize_text(query);
        let compact = normalized
            .contains(char::is_whitespace)
            .then(|| normalized.split_whitespace().collect::<String>());
        let symbol = compact.as_deref().unwrap_or(&normalized);
        let exact = self.select(self.by_symbol.get(symbol), &[]);
        if !exact.is_empty() {
            return exact;
        }
        let key = normalized_search_key(compact.unwrap_or_else(|| normalized.clone()));
        let by_alias = aliases.by_name(&key);
        if !by_alias.is_empty() {
            return by_alias.iter().collect();
        }
        let named = self.select(self.by_name.get(&key), &[]);
        if !named.is_empty() {
            return named;
        }
        if let Some(grouped) = bracketed(&normalized) {
            let qualified = self.qualified(&grouped);
            if !qualified.is_empty() {
                return qualified;
            }
        }
        self.search_parsed(parse(&normalized), aliases)
    }

    fn search_parsed(&self, parsed: SearchQuery, aliases: &Aliases) -> Vec<&Resolution> {
        if parsed.name.is_empty() {
            return Vec::new();
        }
        let qualified = self.qualified(&parsed);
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
        self.scan(parsed, aliases)
    }

    fn scan(&self, parsed: SearchQuery, aliases: &Aliases) -> Vec<&Resolution> {
        let terms: Vec<Key> = parsed.terms.into_iter().map(Key::new).collect();
        let alternatives: Vec<Key> = aliases
            .by_name(&parsed.name)
            .iter()
            .map(|alias| Key::new(search_key(&alias.name)))
            .collect();
        let candidates: Vec<&Resolution> = self
            .entries
            .iter()
            .filter(|entry| {
                entry.matches_filters(&parsed.filters) && entry.matches_names(&terms, &alternatives)
            })
            .map(|entry| &entry.resolution)
            .collect();
        unique(candidates)
    }

    fn qualified(&self, query: &SearchQuery) -> Vec<&Resolution> {
        let indices = self
            .by_symbol
            .get(&query.name)
            .into_iter()
            .chain(self.by_name.get(&query.name));
        self.select(indices, &query.filters)
    }

    fn select<'a>(
        &self,
        indices: impl IntoIterator<Item = &'a Vec<usize>>,
        filters: &[Filter],
    ) -> Vec<&Resolution> {
        let candidates: Vec<&Resolution> = indices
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
    fn matches_names(&self, terms: &[Key], alternatives: &[Key]) -> bool {
        self.names.iter().any(|name| {
            terms.iter().all(|term| name.contains_term(term))
                || alternatives.iter().any(|alias| name.contains_term(alias))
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
