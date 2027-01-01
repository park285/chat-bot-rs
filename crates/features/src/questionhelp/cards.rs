use chatbot_platform::digest::sha256_hex;

use super::{catalog::CatalogCard, error::Error};

pub(super) type Asset = (&'static str, &'static [u8]);

pub(super) const EMBEDDED: [Asset; 3] = [
    (
        "commands-basic.png",
        include_bytes!("assets/commands-basic.png"),
    ),
    (
        "commands-session-user.png",
        include_bytes!("assets/commands-session-user.png"),
    ),
    (
        "commands-image-tools.png",
        include_bytes!("assets/commands-image-tools.png"),
    ),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub id: String,
    pub asset: String,
    pub sha256: String,
    pub data: &'static [u8],
}

pub(super) fn approve(catalog: &[CatalogCard], assets: &[Asset]) -> Result<Vec<Card>, Error> {
    let cards = catalog
        .iter()
        .map(|source| approve_card(source, assets))
        .collect::<Result<Vec<_>, _>>()?;
    if cards.len() != assets.len() {
        return Err(Error::Invalid(format!(
            "question help catalog cards = {}, embedded assets = {}",
            cards.len(),
            assets.len()
        )));
    }
    Ok(cards)
}

fn approve_card(source: &CatalogCard, assets: &[Asset]) -> Result<Card, Error> {
    let Some(&(_, data)) = assets.iter().find(|(name, _)| *name == source.asset) else {
        return Err(Error::Invalid(format!(
            "question help card {:?} references unknown asset {:?}",
            source.id, source.asset
        )));
    };
    let actual = sha256_hex(data);
    if actual != source.sha256 {
        return Err(Error::Invalid(format!(
            "question help card {:?} SHA-256 = {actual:?}, want approved {:?}",
            source.id, source.sha256
        )));
    }
    Ok(Card {
        id: source.id.clone(),
        asset: source.asset.clone(),
        sha256: source.sha256.clone(),
        data,
    })
}
