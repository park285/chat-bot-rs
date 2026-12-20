use crate::stock::aliases::{Aliases, RULEPACK, Rule, validate_rule};
use crate::stock::{AliasError, RuleError};

fn rule(symbol: &str, aliases: Vec<String>) -> Rule {
    Rule {
        symbol: symbol.to_owned(),
        name: "종목".to_owned(),
        market: "NASDAQ".to_owned(),
        aliases,
    }
}

#[test]
fn embedded_rulepack_loads() {
    let aliases = Aliases::parse(RULEPACK).expect("embedded rulepack is valid");
    assert_eq!(aliases.by_name("삼전").len(), 1);
}

#[test]
fn rules_reject_oversized_symbols_and_aliases() {
    let long_symbol = rule(&"A".repeat(33), vec!["별칭".to_owned()]);
    assert!(matches!(
        validate_rule(&long_symbol),
        Err(RuleError::SymbolTooLong(_))
    ));
    let long_alias = rule("TEST", vec!["가".repeat(81)]);
    assert_eq!(
        validate_rule(&long_alias).err(),
        Some(RuleError::AliasTooLong(0))
    );
    let empty_alias = rule("TEST", vec!["별칭".to_owned(), " ".to_owned()]);
    assert_eq!(
        validate_rule(&empty_alias).err(),
        Some(RuleError::EmptyAlias(1))
    );
    assert_eq!(
        validate_rule(&rule("TEST", Vec::new())).err(),
        Some(RuleError::NoAliases)
    );
}

#[test]
fn rulepack_rejects_unknown_fields_duplicates_and_wrong_schema() {
    let unknown = br#"{"schema_version":2,"rules":[],"extra":1}"#;
    assert!(matches!(
        Aliases::parse(unknown),
        Err(AliasError::Decode(_))
    ));
    let schema = br#"{"schema_version":3,"rules":[{"symbol":"A","name":"n","market":"NYSE","aliases":["a"]}]}"#;
    assert!(matches!(Aliases::parse(schema), Err(AliasError::Schema(3))));
    let duplicate = br#"{"schema_version":2,"rules":[{"symbol":"AA","name":"n","market":"NYSE","aliases":["first"]},{"symbol":"AA","name":"m","market":"NYSE","aliases":["second"]}]}"#;
    assert!(matches!(
        Aliases::parse(duplicate),
        Err(AliasError::DuplicateSymbol { .. })
    ));
    let repeated_key = br#"{"schema_version":2,"schema_version":2,"rules":[]}"#;
    assert!(Aliases::parse(repeated_key).is_err());
}
