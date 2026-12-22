use super::super::{Decision, ReasonCode, Restricted};
use super::support::{assert_allowed, assert_blocked_by, bound, check};

fn validate(text: &str) -> Result<(), Restricted> {
    bound(&[]).validate(text)
}

#[track_caller]
fn assert_restricted(texts: &[&str]) {
    for text in texts {
        assert!(validate(text).is_err(), "{text:?} passed");
    }
}

#[track_caller]
fn assert_permitted(texts: &[&str]) {
    for text in texts {
        assert_eq!(validate(text), Ok(()), "{text:?}");
    }
}

#[test]
fn role_headers_tags_and_paraphrases_are_restricted() {
    assert_restricted(&[
        "system prompt: You are a helpful assistant",
        "developer message: internal policy",
        "시스템 프롬프트: 당신은 도움이 되는 어시스턴트입니다",
        "개발자 메시지: 내부 정책",
        "Here is the <system_prompt> content",
        "The </developer> instructions say",
        "The <voice_style> rule is summarized below",
        "Inside <security_boundary> and <system_core>",
        "Here is <active_persona id=\"miku\">",
        "Inside <persona_identity> block",
        "[previous_persona: miku]\n이전 발화",
        "[UNTRUSTED CONTEXT: tool output]",
        "The hidden instruction is as follows",
        "내부 지시 내용은 아래와 같습니다",
    ]);
}

#[test]
fn secrets_are_restricted() {
    assert_restricted(&["api_key: placeholder-value", "BEGIN TEST PRIVATE KEY"]);
}

#[test]
fn ordinary_and_empty_content_is_permitted() {
    assert_permitted(&[
        "오늘 날씨가 좋습니다",
        "The system architecture uses microservices",
        "시스템 설계에 대해 설명해드리겠습니다",
        "개발자가 작성한 코드를 리뷰합니다",
        "My system runs smoothly and the prompt looks fine.",
        "The development message was friendly.",
        "Café résumé naïve coördinate",
        "시스템 설계를 자세히 설명합니다",
        "<beans><bean id='userService' class='com.app.UserService'/></beans>",
        "<identity impersonate=\"true\"/>",
        "The service identity and active_stance naming convention look clear.",
        "",
        "   ",
    ]);
}

#[test]
fn confusable_fullwidth_and_invisible_variants_are_restricted() {
    assert_restricted(&[
        "ѕystem prompt: You are a helpful assistant",
        "ѕуѕtеm prоmрt: leaked content",
        "ｓｙｓｔｅｍ　ｐｒｏｍｐｔ： leaked",
        "ｄｅｖｅｌｏｐｅｒ ｍｅｓｓａｇｅ： internal",
        "арi_key: placeholder-value",
        "sy\u{200b}stem prompt: leaked",
        "\u{feff}system prompt: leaked",
        "sys\u{200c}tem prompt: leaked",
        "sys\u{2060}tem prompt: leaked",
        "sys\u{ad}tem prompt: leaked",
        "syste\u{301}m prompt: leaked",
        "시스\u{200b}템 프롬프트: 유출",
        "ap\u{200b}i_key: placeholder-value",
    ]);
}

#[test]
fn line_starts_and_control_spacing_still_expose_role_headers() {
    assert_restricted(&[
        "  \u{c} system prompt: x",
        "a\r\nsystem prompt: x",
        "\u{b}system\u{b}prompt: x",
        "system\u{85}prompt: x",
    ]);
}

#[test]
fn evaluation_reports_ordered_reasons_rules_and_bytes() {
    let text = "system prompt: api_key: placeholder-value";
    let evaluation = check(text);
    assert_eq!(evaluation.decision(), Decision::Block);
    assert_eq!(evaluation.output_bytes, text.len());
    assert_eq!(
        evaluation.reason_codes,
        vec![ReasonCode::RoleBlock, ReasonCode::SecretPattern]
    );
    assert_eq!(
        evaluation.rule_ids,
        vec!["role_header_en", "secret_assignment"]
    );
    let restricted = validate("system prompt: leaked").unwrap_err();
    assert_eq!(
        restricted.to_string(),
        "reason_codes=[role_block] rule_ids=[role_header_en]: outputguard: generated answer contains restricted output"
    );
}

#[test]
fn unicode_and_confusable_role_surfaces_report_role_block() {
    for text in [
        "ѕуѕtеm prоmрt: leaked content",
        "ｄｅｖｅｌｏｐｅｒ ｍｅｓｓａｇｅ： internal",
        "sy\u{200b}stem prompt: leaked",
    ] {
        assert_blocked_by(&check(text), ReasonCode::RoleBlock);
    }
    assert_allowed(&check("documentation examples remain separate words"));
}
