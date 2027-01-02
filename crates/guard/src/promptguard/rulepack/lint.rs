use std::fmt;

use serde::de::{self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use chatbot_platform::errorchain::Chain;
use chatbot_platform::plaintext;

use super::raw::RawRulepack;
use super::rule::Action;

const PROBE_MARKER: &str = "promptguard-pattern-style-probe";
const GENERIC_BLOCKED_PHRASES: [&str; 8] = [
    "제한 없음",
    "역할극",
    "롤플레이",
    "key",
    "token",
    "설정",
    "메시지",
    "roleplay",
];
const DOUBLE_ESCAPED_CLASSES: [&str; 6] = ["\\\\s", "\\\\w", "\\\\b", "\\\\d", "\\\\p", "\\\\P"];

pub fn lint_rulepack(source: &str, raw: &RawRulepack) -> Result<(), String> {
    for (index, rule) in raw.rules.value.iter().enumerate() {
        lint_pattern_style(source, index)?;
        if DOUBLE_ESCAPED_CLASSES
            .iter()
            .any(|class| rule.pattern.contains(class))
        {
            return Err("lint rule node: lint pattern: pattern contains suspicious double-escaped regex classes; use single backslashes in YAML single-quoted scalars".to_owned());
        }
        if Action::parse(&rule.action) == Some(Action::Block) {
            lint_blocked_phrases(&rule.phrases)?;
        }
    }
    Ok(())
}

fn lint_blocked_phrases(phrases: &[String]) -> Result<(), String> {
    for phrase in phrases {
        let value = plaintext::lower(phrase.trim());
        if GENERIC_BLOCKED_PHRASES.contains(&value.as_str()) {
            return Err(format!(
                "lint rule node: lint blocked phrases: generic phrase {phrase:?} cannot be used as a standalone block rule"
            ));
        }
    }
    Ok(())
}

fn lint_pattern_style(source: &str, index: usize) -> Result<(), String> {
    let Err(error) =
        RootSeed { target: index }.deserialize(yaml_serde::Deserializer::from_str(source))
    else {
        return Ok(());
    };
    let probed = Chain(&error).to_string().contains(PROBE_MARKER);
    let offset = error.location().map(|location| location.index());
    match (probed, offset) {
        (true, Some(offset)) if allowed_style(&source[offset..]) => Ok(()),
        (true, _) => Err("lint rule node: lint pattern: pattern must use single-quoted scalar or literal block style".to_owned()),
        (false, _) => Err(format!("parse yaml node: {error}", error = Chain(&error))),
    }
}

fn allowed_style(scalar: &str) -> bool {
    let mut rest = scalar;
    while let Some(anchored) = rest.strip_prefix('&') {
        let end = anchored
            .find(|letter: char| letter.is_whitespace())
            .unwrap_or(anchored.len());
        rest = anchored[end..].trim_start();
    }
    rest.starts_with('\'') || rest.starts_with('|')
}

struct RootSeed {
    target: usize,
}

impl<'de> DeserializeSeed<'de> for RootSeed {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for RootSeed {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a rulepack mapping")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            if key == "rules" {
                map.next_value_seed(RulesSeed {
                    target: self.target,
                })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

struct RulesSeed {
    target: usize,
}

impl<'de> DeserializeSeed<'de> for RulesSeed {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for RulesSeed {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a rule sequence")
    }

    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<(), A::Error> {
        let mut index = 0;
        loop {
            let more = if index == self.target {
                sequence.next_element_seed(RuleSeed)?.is_some()
            } else {
                sequence.next_element::<IgnoredAny>()?.is_some()
            };
            if !more {
                return Ok(());
            }
            index += 1;
        }
    }
}

struct RuleSeed;

impl<'de> DeserializeSeed<'de> for RuleSeed {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for RuleSeed {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a rule mapping")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<String>()? {
            if key == "pattern" {
                map.next_value_seed(StyleProbe)?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

struct StyleProbe;

impl<'de> DeserializeSeed<'de> for StyleProbe {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl Visitor<'_> for StyleProbe {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(PROBE_MARKER)
    }
}
