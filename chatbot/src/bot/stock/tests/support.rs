use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::bot::stock::{CatalogSource, Resolver};
use crate::bot::stock::{DataError, Failure, Listing};
use crate::market::{Code, Market, SecurityType};

pub(super) type MarketListings = (Market, Vec<Listing>);

pub(super) struct CatalogStub {
    stocks: Vec<MarketListings>,
    failing: Mutex<Option<Market>>,
    calls: AtomicUsize,
}

impl CatalogStub {
    pub(super) fn new(stocks: Vec<MarketListings>) -> Arc<Self> {
        Arc::new(Self {
            stocks,
            failing: Mutex::new(None),
            calls: AtomicUsize::new(0),
        })
    }

    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(super) fn fail(&self, market: Option<Market>) {
        *self.failing.lock().unwrap_or_else(PoisonError::into_inner) = market;
    }
}

pub(super) fn catalog_failure() -> DataError {
    DataError {
        failure: Failure::Unavailable,
        source: "catalog fixture failure".into(),
    }
}

impl CatalogSource for CatalogStub {
    fn list_stocks(
        &self,
        market: Market,
    ) -> impl Future<Output = Result<Vec<Listing>, DataError>> + Send {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let failing = *self.failing.lock().unwrap_or_else(PoisonError::into_inner) == Some(market);
        let stocks = self
            .stocks
            .iter()
            .find(|(known, _)| *known == market)
            .map_or_default(|(_, stocks)| stocks.clone());
        async move {
            tokio::task::yield_now().await;
            if failing {
                return Err(catalog_failure());
            }
            Ok(stocks)
        }
    }
}

pub(super) fn listed(symbol: &str, name: &str, kind: SecurityType, common: bool) -> Listing {
    Listing {
        symbol: symbol.to_owned(),
        name: name.to_owned(),
        security_type: Code::Known(kind),
        is_common_share: common,
    }
}

pub(super) fn common(symbol: &str, name: &str) -> Listing {
    listed(symbol, name, SecurityType::Stock, true)
}

pub(super) fn resolver(stub: &Arc<CatalogStub>) -> Resolver<Arc<CatalogStub>> {
    Resolver::new(Arc::clone(stub)).expect("embedded alias rulepack loads")
}
