use crate::guardtext::normalize_views;
use chatbot_platform::errorchain::Chain;
use chatbot_platform::plaintext;

use super::super::pattern::{self, Pattern};
use super::super::policy::{KindSet, SegmentKind, View};
use super::super::program::DecodeProgram;
use super::load::RawRule;
use super::{
    Action, CompiledRule, LiteralGroups, MAX_RULE_OCCURRENCES, MAX_SENTENCE_BREAK_CHARS, MatchMode,
    RuleType,
};

struct Selectors {
    action: Action,
    view: View,
    segments: KindSet,
}

pub fn compile_rules(rules: &[RawRule]) -> Result<Vec<CompiledRule>, String> {
    rules
        .iter()
        .map(|rule| {
            compile_rule(rule).map_err(|error| format!("compile rule {:?}: {error}", rule.id))
        })
        .collect()
}

fn compile_rule(raw: &RawRule) -> Result<CompiledRule, String> {
    if raw.id.trim().is_empty() {
        return Err("invalid rule: missing id".to_owned());
    }
    let selectors = compile_selectors(raw)?;
    let mut rule = base_rule(raw, &selectors)?;
    compile_matcher(&mut rule, raw)?;
    compile_masking(&mut rule, raw)?;
    if rule.view == View::Raw && rule.rule_type == RuleType::Regex {
        (rule.raw_case_prefilter, rule.raw_case_stable_prefilter) =
            raw_case_prefilters(&rule.required_literal_groups);
    }
    rule.required_literal_groups =
        normalize_prefilter_literal_groups(&rule.required_literal_groups);
    rule.aggregate_prefilter = best_required_literal_group(&rule.required_literal_groups);
    validate(&rule, raw)?;
    rule.decode_programs = compile_decode_programs(&rule)?;
    Ok(rule)
}

fn base_rule(raw: &RawRule, selectors: &Selectors) -> Result<CompiledRule, String> {
    let family = raw.family.trim();
    let rule_type = match plaintext::lower(raw.rule_type.trim()).as_str() {
        "regex" => RuleType::Regex,
        "phrases" => RuleType::Phrases,
        _ => {
            return Err(format!(
                "compile matcher: unknown rule type {:?}",
                raw.rule_type
            ));
        }
    };
    let weight = if selectors.action == Action::Block && raw.weight == 0.0 {
        1.0
    } else {
        raw.weight
    };
    Ok(CompiledRule {
        id: raw.id.clone(),
        family: if family.is_empty() {
            raw.id.clone()
        } else {
            family.to_owned()
        },
        rule_type,
        action: selectors.action,
        view: selectors.view,
        segments: selectors.segments,
        pattern: None,
        decode_programs: Vec::new(),
        phrases: Vec::new(),
        weight,
        match_mode: MatchMode::Unset,
        max_occurrences: 0,
        required_literal_groups: Vec::new(),
        required_literal_branches: Vec::new(),
        raw_case_prefilter: Vec::new(),
        raw_case_stable_prefilter: Vec::new(),
        aggregate_prefilter: Vec::new(),
        exclude: Vec::new(),
        exclude_literal_groups: Vec::new(),
        sentence_break: 0,
        max_match_chars: None,
        mask_key: String::new(),
        required_literal_masks: Vec::new(),
    })
}

fn compile_selectors(raw: &RawRule) -> Result<Selectors, String> {
    let action = Action::parse(&raw.action).ok_or_else(|| {
        format!(
            "compile selectors: {}: unknown action {:?}",
            raw.id, raw.action
        )
    })?;
    let view = View::parse(&raw.view)
        .ok_or_else(|| format!("compile selectors: {}: unknown view {:?}", raw.id, raw.view))?;
    let segments = if raw.segments.is_empty() {
        if action == Action::Block {
            KindSet::default().with(SegmentKind::Plain)
        } else {
            KindSet::all()
        }
    } else {
        raw.segments
            .iter()
            .try_fold(KindSet::default(), |set, value| {
                SegmentKind::parse(value)
                    .map(|kind| set.with(kind))
                    .ok_or_else(|| {
                        format!("compile selectors: {}: unknown segment {value:?}", raw.id)
                    })
            })?
    };
    Ok(Selectors {
        action,
        view,
        segments,
    })
}

fn compile_matcher(rule: &mut CompiledRule, raw: &RawRule) -> Result<(), String> {
    match rule.rule_type {
        RuleType::Regex => {
            if raw.pattern.trim().is_empty() {
                return Err(format!(
                    "assign regex matcher: invalid regex rule {}",
                    raw.id
                ));
            }
            let regex = Pattern::new(&format!("(?i){}", raw.pattern)).map_err(|error| {
                format!(
                    "assign regex matcher: compile regex {}: {error}",
                    raw.id,
                    error = Chain(&error)
                )
            })?;
            rule.required_literal_groups = pattern::literal_groups(regex.root());
            rule.required_literal_branches = pattern::literal_branches(regex.root());
            rule.pattern = Some(regex);
        }
        RuleType::Phrases => {
            rule.phrases = phrase_literals(raw, rule.view);
            if rule.phrases.is_empty() {
                return Err(format!(
                    "assign phrase matcher: invalid phrases rule {}",
                    raw.id
                ));
            }
            rule.required_literal_groups = vec![rule.phrases.clone()];
        }
    }
    Ok(())
}

fn phrase_literals(raw: &RawRule, view: View) -> Vec<String> {
    raw.phrases
        .iter()
        .map(|phrase| phrase.trim())
        .filter(|phrase| !phrase.is_empty())
        .map(|phrase| {
            let views = normalize_views(phrase);
            match view {
                View::Raw => plaintext::lower(&views.raw),
                View::Joined | View::AggregateJoined => views.joined,
                View::Norm | View::AggregateNorm => views.norm,
            }
        })
        .collect()
}

fn compile_masking(rule: &mut CompiledRule, raw: &RawRule) -> Result<(), String> {
    for value in &raw.exclude {
        if value.trim().is_empty() {
            return Err(format!(
                "compile exclusions: empty exclusion in rule {}",
                raw.id
            ));
        }
        let exclusion = Pattern::new(value).map_err(|error| {
            format!(
                "compile exclusions: compile exclusion {}: {error}",
                raw.id,
                error = Chain(&error)
            )
        })?;
        if exclusion.is_match("") {
            return Err(format!(
                "compile exclusions: exclusion in rule {} matches empty text",
                raw.id
            ));
        }
        rule.exclude_literal_groups
            .push(pattern::literal_groups(exclusion.root()));
        rule.exclude.push(exclusion);
    }
    rule.sentence_break = usize::try_from(raw.sentence_break).unwrap_or(usize::MAX);
    rule.max_occurrences = match raw.max_occurrences {
        0 => 1,
        value => usize::try_from(value).unwrap_or(0),
    };
    rule.match_mode = match plaintext::lower(raw.match_mode.trim()).as_str() {
        "" => MatchMode::Unset,
        "token" => MatchMode::Token,
        "substring" => MatchMode::Substring,
        _ => return Err(format!("validate rule: {}: unsupported match_mode", raw.id)),
    };
    if !rule.masks_text() {
        return Ok(());
    }
    rule.mask_key = format!("{} {:?}", raw.sentence_break, raw.exclude);
    rule.max_match_chars = rule
        .pattern
        .as_ref()
        .and_then(|regex| pattern::max_match_chars(regex.root()));
    Ok(())
}

fn raw_case_prefilters(groups: &LiteralGroups) -> (LiteralGroups, LiteralGroups) {
    let mut stable = Vec::new();
    let mut varies = false;
    for group in groups {
        let group_varies = group.iter().any(|literal| {
            normalize_views(literal).norm != normalize_views(&simple_upper(literal)).norm
        });
        varies |= group_varies;
        if !group_varies {
            stable.push(group.clone());
        }
    }
    if !varies {
        return (Vec::new(), Vec::new());
    }
    (groups.clone(), normalize_prefilter_literal_groups(&stable))
}

fn simple_upper(text: &str) -> String {
    text.chars()
        .map(|letter| {
            let mut upper = letter.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(single), None) => single,
                _ => letter,
            }
        })
        .collect()
}

pub fn normalize_prefilter_literal_groups(groups: &[Vec<String>]) -> LiteralGroups {
    pattern::normalize_literal_groups(groups)
}

pub fn best_required_literal_group(groups: &[Vec<String>]) -> Vec<String> {
    pattern::best_literal_group(groups)
}

fn validate(rule: &CompiledRule, raw: &RawRule) -> Result<(), String> {
    let id = &rule.id;
    let invalid = |message: &str| Err(format!("validate rule: {id}: {message}"));
    if !rule.weight.is_finite() {
        return invalid("weight must be finite");
    }
    if rule.weight < 0.0 {
        return invalid("negative weight is unsupported");
    }
    if rule.action != Action::Block && rule.weight <= 0.0 {
        return invalid("non-block rule requires positive weight");
    }
    if raw.max_occurrences < 0 || rule.max_occurrences == 0 {
        return invalid("max_occurrences must be positive");
    }
    if rule.max_occurrences > MAX_RULE_OCCURRENCES {
        return invalid(&format!("max_occurrences exceeds {MAX_RULE_OCCURRENCES}"));
    }
    validate_masking(rule, raw)?;
    match (rule.rule_type, rule.match_mode) {
        (RuleType::Phrases, MatchMode::Unset) => {
            invalid("phrases require match_mode token or substring")
        }
        (RuleType::Regex, MatchMode::Token | MatchMode::Substring) => {
            invalid("match_mode is only valid for phrases")
        }
        _ => Ok(()),
    }
}

fn validate_masking(rule: &CompiledRule, raw: &RawRule) -> Result<(), String> {
    let id = &rule.id;
    let out_of_range = raw.sentence_break < 0 || rule.sentence_break > MAX_SENTENCE_BREAK_CHARS;
    if out_of_range {
        return Err(format!(
            "validate rule: {id}: sentence_break must be between 0 and {MAX_SENTENCE_BREAK_CHARS}"
        ));
    }
    let unbounded = rule.rule_type != RuleType::Regex
        || rule.view == View::Raw
        || rule.max_match_chars.is_none();
    if rule.masks_text() && unbounded {
        return Err(format!(
            "validate rule: {id}: exclude and sentence_break require a bounded regex rule on a normalized view"
        ));
    }
    Ok(())
}

fn quote_meta(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len());
    for value in text.chars() {
        if r"\.+*?()|[]{}^$".contains(value) {
            quoted.push('\\');
        }
        quoted.push(value);
    }
    quoted
}

fn compile_decode_programs(rule: &CompiledRule) -> Result<Vec<DecodeProgram>, String> {
    if let Some(regex) = &rule.pattern {
        return DecodeProgram::new(regex)
            .map(|program| vec![program])
            .map_err(|error| format!("compile decode matcher: {error}"));
    }
    rule.phrases
        .iter()
        .map(|phrase| {
            let quoted = quote_meta(phrase);
            let source = if rule.match_mode == MatchMode::Token {
                format!("(?:^|[^\\p{{L}}\\p{{N}}]){quoted}(?:$|[^\\p{{L}}\\p{{N}}])")
            } else {
                quoted
            };
            Pattern::new(&source)
                .map_err(|error| Chain(&error).to_string())
                .and_then(|regex| DecodeProgram::new(&regex))
                .map_err(|error| format!("compile decode matcher: {error}"))
        })
        .collect()
}
