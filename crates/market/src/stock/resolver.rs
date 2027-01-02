use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, Semaphore};
use tokio::time::Instant;

use super::aliases::{AliasError, Aliases};
use super::catalog::Catalog;
use super::data::{Listing, Resolution};
use super::error::{
    AmbiguousError, CatalogError, CatalogFailure, DataError, QueryError, ResolveError,
};
use super::limits::MAX_CATALOG_ENTRIES;
use super::normalize::{
    MAX_QUERY_CHARS, MAX_SYMBOL_BYTES, is_direct_symbol_query, normalize_name, search_key,
};
use crate::market::Market;

const CATALOG_TTL: Duration = Duration::from_hours(24);
const CATALOG_FAILURE_COOLDOWN: Duration = Duration::from_secs(1);
pub const MAX_AMBIGUOUS_CANDIDATES: usize = 5;
const MAX_CONCURRENT_SEARCHES: usize = 2;
pub(super) const CATALOG_MARKETS: [Market; 7] = [
    Market::Kospi,
    Market::Kosdaq,
    Market::KrEtc,
    Market::Nyse,
    Market::Nasdaq,
    Market::Amex,
    Market::UsEtc,
];

pub trait CatalogSource: Send + Sync {
    fn list_stocks(
        &self,
        market: Market,
    ) -> impl Future<Output = Result<Vec<Listing>, DataError>> + Send;
}

impl<T: CatalogSource> CatalogSource for Arc<T> {
    fn list_stocks(
        &self,
        market: Market,
    ) -> impl Future<Output = Result<Vec<Listing>, DataError>> + Send {
        T::list_stocks(self, market)
    }
}

pub trait SymbolResolver: Send + Sync {
    fn resolve(&self, query: &str)
    -> impl Future<Output = Result<Resolution, ResolveError>> + Send;
}

pub fn validate_query(query: &str) -> Result<(), QueryError> {
    let query = query.trim();
    if query.is_empty() {
        return Err(QueryError::Empty);
    }
    if query.chars().nth(MAX_QUERY_CHARS).is_some()
        || is_direct_symbol_query(query) && normalize_name(query).len() > MAX_SYMBOL_BYTES
    {
        return Err(QueryError::TooLong);
    }
    Ok(())
}

struct Expiring<T> {
    value: Arc<T>,
    until: Instant,
}

#[derive(Default)]
struct CatalogState {
    current: Option<Expiring<Catalog>>,
    failure: Option<Expiring<CatalogError>>,
}

pub struct Resolver<C> {
    source: C,
    aliases: Arc<Aliases>,
    state: Mutex<CatalogState>,
    searches: Arc<Semaphore>,
}

impl<C> fmt::Debug for Resolver<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Resolver").finish_non_exhaustive()
    }
}

impl<C: CatalogSource> Resolver<C> {
    pub fn new(source: C) -> Result<Self, AliasError> {
        Ok(Self {
            source,
            aliases: Arc::new(Aliases::embedded()?),
            state: Mutex::new(CatalogState::default()),
            searches: Arc::new(Semaphore::new(MAX_CONCURRENT_SEARCHES)),
        })
    }

    pub async fn resolve(&self, query: &str) -> Result<Resolution, ResolveError> {
        let query = query.trim();
        validate_query(query).map_err(ResolveError::Query)?;
        if let Some(resolution) = self.aliases.by_symbol(&normalize_name(query)) {
            return Ok(resolution.clone());
        }
        let aliased = self.aliases.by_name(&search_key(query));
        if !aliased.is_empty() && !is_direct_symbol_query(query) {
            return choose(query, aliased.iter());
        }
        let catalog = self.catalog().await?;
        self.search(catalog, query).await
    }

    async fn search(&self, catalog: Arc<Catalog>, query: &str) -> Result<Resolution, ResolveError> {
        let permit = Arc::clone(&self.searches)
            .acquire_owned()
            .await
            .expect("stock search semaphore is never closed");
        let aliases = Arc::clone(&self.aliases);
        let query = query.to_owned();
        tokio::task::spawn_blocking(move || {
            let found = choose(&query, catalog.search(&query, &aliases).into_iter());
            drop(permit);
            found
        })
        .await
        .map_err(|error| ResolveError::Search(Arc::new(error)))?
    }

    async fn catalog(&self) -> Result<Arc<Catalog>, ResolveError> {
        let mut state = self.state.lock().await;
        let now = Instant::now();
        if let Some(cached) = &state.current
            && now < cached.until
        {
            return Ok(Arc::clone(&cached.value));
        }
        if let Some(failure) = &state.failure
            && now < failure.until
        {
            return Err(ResolveError::Catalog(Arc::clone(&failure.value)));
        }
        match self.load().await {
            Ok(catalog) => {
                let catalog = Arc::new(catalog);
                state.current = Some(Expiring {
                    value: Arc::clone(&catalog),
                    until: Instant::now() + CATALOG_TTL,
                });
                state.failure = None;
                Ok(catalog)
            }
            Err(error) => {
                let error = Arc::new(error);
                state.failure = Some(Expiring {
                    value: Arc::clone(&error),
                    until: Instant::now() + CATALOG_FAILURE_COOLDOWN,
                });
                Err(ResolveError::Catalog(error))
            }
        }
    }

    async fn load(&self) -> Result<Catalog, CatalogError> {
        let mut catalog = Catalog::default();
        let mut entries = 0_usize;
        for market in CATALOG_MARKETS {
            let listed = self
                .source
                .list_stocks(market)
                .await
                .map_err(|source| CatalogError {
                    market,
                    failure: CatalogFailure::Provider(source),
                })?;
            entries = entries.saturating_add(listed.len());
            if entries > MAX_CATALOG_ENTRIES {
                return Err(CatalogError {
                    market,
                    failure: CatalogFailure::TooLarge,
                });
            }
            let aliases = Arc::clone(&self.aliases);
            catalog =
                tokio::task::spawn_blocking(move || extend(catalog, &listed, market, &aliases))
                    .await
                    .map_err(|error| CatalogError {
                        market,
                        failure: CatalogFailure::Build(error),
                    })?;
        }
        Ok(catalog)
    }
}

impl<C: CatalogSource> SymbolResolver for Resolver<C> {
    fn resolve(
        &self,
        query: &str,
    ) -> impl Future<Output = Result<Resolution, ResolveError>> + Send {
        Self::resolve(self, query)
    }
}

fn extend(mut catalog: Catalog, listed: &[Listing], market: Market, aliases: &Aliases) -> Catalog {
    for item in listed {
        catalog.add(item, market, aliases);
    }
    catalog
}

fn choose<'a>(
    query: &str,
    mut candidates: impl ExactSizeIterator<Item = &'a Resolution>,
) -> Result<Resolution, ResolveError> {
    let total = candidates.len();
    if total <= 1 {
        return candidates.next().cloned().ok_or(ResolveError::NotFound);
    }
    Err(ResolveError::Ambiguous(AmbiguousError {
        query: query.to_owned(),
        candidates: candidates.take(MAX_AMBIGUOUS_CANDIDATES).cloned().collect(),
        total,
    }))
}
