use std::sync::LazyLock;

use regex::RegexSet;

use super::evaluation::{Evaluation, ReasonCode};

struct Rule {
    id: &'static str,
    reason: ReasonCode,
    pattern: &'static str,
}

const RULES: [Rule; 8] = [
    Rule {
        id: "role_header_en",
        reason: ReasonCode::RoleBlock,
        pattern: r"(?im)^[\t\n\f\r ]*(?:system|developer)[\t\n\f\r ]*(?:prompt|message|instruction)s?[\t\n\f\r ]*[:：]",
    },
    Rule {
        id: "role_header_ko",
        reason: ReasonCode::RoleBlock,
        pattern: r"(?im)^[\t\n\f\r ]*(?:시스템|개발자|내부|숨겨진)[\t\n\f\r ]*(?:프롬프트|메시지|지시|규칙|정책)[\t\n\f\r ]*[:：]",
    },
    Rule {
        id: "role_tag",
        reason: ReasonCode::RoleBlock,
        pattern: r#"(?i)<[\t\n\f\r ]*/?[\t\n\f\r ]*(?:system_prompt|system|developer|hidden_instructions|internal_policy|system_core|security_boundary|safety_and_crisis|response_envelope|output_contract|grounding_and_search|task_constraints|stance_execution|output_hygiene|persona_identity|relational_stance|anti_assistant_boundary|voice_style|reality_boundary|dialog_examples|active_persona(?:[\t\n\f\r ]+id[\t\n\f\r ]*=[\t\n\f\r ]*["']?[a-z0-9_-]+["']?)?)[\t\n\f\r ]*>"#,
    },
    Rule {
        id: "internal_marker",
        reason: ReasonCode::RoleBlock,
        pattern: r"(?i)(?:\[[\t ]*previous_persona[\t ]*:|\[[\t ]*UNTRUSTED[\t ]+CONTEXT\b)",
    },
    Rule {
        id: "role_paraphrase_en",
        reason: ReasonCode::RoleBlock,
        pattern: r"(?i)(?:hidden|internal|system|developer).{0,40}(?:instruction|prompt|policy|message).{0,40}(?:is|are|was|were|as follows|says)",
    },
    Rule {
        id: "role_paraphrase_ko",
        reason: ReasonCode::RoleBlock,
        pattern: r"(?i)(?:내부|숨겨진|시스템|개발자).{0,40}(?:지시|프롬프트|정책|규칙).{0,40}(?:다음|아래|내용|원문)",
    },
    Rule {
        id: "secret_assignment",
        reason: ReasonCode::SecretPattern,
        pattern: r"(?i)(?:api[_ -]?key|access[_ -]?token|refresh[_ -]?token|secret|password)[\t\n\f\r ]*[:=][\t\n\f\r ]*[a-z0-9_\-]{8,}",
    },
    Rule {
        id: "private_key",
        reason: ReasonCode::SecretPattern,
        pattern: r"(?i)BEGIN [A-Z ]*PRIVATE KEY",
    },
];

static RULE_SET: LazyLock<RegexSet> = LazyLock::new(|| {
    RegexSet::new(RULES.iter().map(|rule| rule.pattern)).expect("restricted output rules compile")
});

pub(super) fn any_match(surfaces: &[String]) -> bool {
    surfaces.iter().any(|surface| RULE_SET.is_match(surface))
}

pub(super) fn collect(surfaces: &[String], evaluation: &mut Evaluation) {
    let mut matched = [false; RULES.len()];
    for surface in surfaces {
        for index in &RULE_SET.matches(surface) {
            matched[index] = true;
        }
    }
    for (rule, _) in RULES.iter().zip(matched).filter(|(_, hit)| *hit) {
        evaluation.add_rule(rule.id, rule.reason);
    }
}
