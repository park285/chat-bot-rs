use std::collections::HashSet;

use chatbot_platform::jsonstrict;
use serde::Deserialize;

use super::error::Error;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Entry {
    pub syntax: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CatalogCard {
    pub id: String,
    pub title: String,
    pub asset: String,
    pub sha256: String,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Catalog {
    pub schema_version: i64,
    pub heading: String,
    pub text_command_label: String,
    pub text_command: String,
    pub cards: Vec<CatalogCard>,
    pub notes: Vec<String>,
    pub examples: Vec<String>,
}

pub(super) fn parse(json: &str) -> Result<Catalog, Error> {
    let catalog: Catalog = jsonstrict::from_str(json).map_err(Error::Parse)?;
    catalog.validate().map_err(Error::Invalid)?;
    Ok(catalog)
}

impl Catalog {
    fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err(format!(
                "question help catalog schema_version = {}, want 1",
                self.schema_version
            ));
        }
        if [&self.heading, &self.text_command_label, &self.text_command]
            .into_iter()
            .any(|text| blank(text))
        {
            return Err("question help catalog text metadata must not be blank".to_owned());
        }
        if self.cards.is_empty() {
            return Err("question help catalog must include cards".to_owned());
        }
        validate_cards(&self.cards)
            .map_err(|problem| format!("validate question help catalog cards: {problem}"))?;
        validate_strings("note", &self.notes)
            .map_err(|problem| format!("validate question help catalog notes: {problem}"))?;
        validate_strings("example", &self.examples)
            .map_err(|problem| format!("validate question help catalog examples: {problem}"))
    }

    pub(super) fn plaintext(&self) -> String {
        let mut lines = vec![
            self.heading.clone(),
            String::new(),
            self.text_command_label.clone(),
            self.text_command.clone(),
        ];
        for card in &self.cards {
            lines.extend([String::new(), card.title.clone()]);
            for entry in &card.entries {
                lines.extend([entry.syntax.clone(), format!("  {}", entry.description)]);
            }
        }
        push_section(&mut lines, "안내", &self.notes);
        push_section(&mut lines, "예시", &self.examples);
        lines.join("\n")
    }
}

fn push_section(lines: &mut Vec<String>, title: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    lines.extend([String::new(), title.to_owned()]);
    lines.extend(items.iter().map(|item| format!("- {item}")));
}

fn validate_cards(cards: &[CatalogCard]) -> Result<(), String> {
    let (mut ids, mut assets) = (HashSet::new(), HashSet::new());
    for (index, card) in cards.iter().enumerate() {
        if [&card.id, &card.title, &card.asset, &card.sha256]
            .into_iter()
            .any(|text| blank(text))
        {
            return Err(format!(
                "question help catalog card {index} metadata must not be blank"
            ));
        }
        if !ids.insert(card.id.as_str()) {
            return Err(format!(
                "question help catalog card id {:?} is duplicated",
                card.id
            ));
        }
        if !assets.insert(card.asset.as_str()) {
            return Err(format!(
                "question help catalog asset {:?} is duplicated",
                card.asset
            ));
        }
        validate_entries(card)?;
    }
    Ok(())
}

fn validate_entries(card: &CatalogCard) -> Result<(), String> {
    if card.entries.is_empty() {
        return Err(format!(
            "question help catalog card {:?} must include entries",
            card.id
        ));
    }
    match card
        .entries
        .iter()
        .position(|entry| blank(&entry.syntax) || blank(&entry.description))
    {
        Some(index) => Err(format!(
            "question help catalog card {:?} entry {index} must not be blank",
            card.id
        )),
        None => Ok(()),
    }
}

fn validate_strings(kind: &str, values: &[String]) -> Result<(), String> {
    match values.iter().position(|value| blank(value)) {
        Some(index) => Err(format!(
            "question help catalog {kind} {index} must not be blank"
        )),
        None => Ok(()),
    }
}

fn blank(text: &str) -> bool {
    text.trim().is_empty()
}
