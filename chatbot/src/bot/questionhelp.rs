mod cards;
mod catalog;
mod limiter;
#[cfg(test)]
mod tests;

use thiserror::Error as DeriveError;

pub use cards::Card;
pub use catalog::{Catalog, CatalogCard, Entry};
pub use limiter::{DEFAULT_WINDOW, LimitError, Limiter};

const CATALOG_JSON: &str = include_str!("questionhelp/assets/catalog.json");

pub struct Help {
    catalog: Catalog,
    cards: Vec<Card>,
    plaintext: String,
}

impl Help {
    pub fn embedded() -> Result<Self, Error> {
        Self::assemble(CATALOG_JSON, &cards::EMBEDDED)
    }

    fn assemble(json: &str, assets: &[cards::Asset]) -> Result<Self, Error> {
        let catalog = catalog::parse(json)?;
        let cards = cards::approve(&catalog.cards, assets)?;
        let plaintext = catalog.plaintext();
        Ok(Self {
            catalog,
            cards,
            plaintext,
        })
    }

    pub const fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn cards(&self) -> &[Card] {
        &self.cards
    }

    pub fn plaintext(&self) -> &str {
        &self.plaintext
    }
}

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("parse question help catalog")]
    Parse(#[source] serde_json::Error),
    #[error("{0}")]
    Invalid(String),
}
