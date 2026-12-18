use super::{Case, assert_cases};
use crate::parse::{Command, command_rest};

const MEDIA_INTENTS: &[Case] = &[
    (
        "!질문 이미지 이 사진 뭐야?",
        Some(Command::AskImage("이 사진 뭐야?")),
    ),
    (
        "!질문 사진 이거 설명해줘",
        Some(Command::AskImage("이거 설명해줘")),
    ),
    ("!질문 이미지", Some(Command::AskImageTip)),
    ("!질문 이게 뭐야?", Some(Command::Ask("이게 뭐야?"))),
    ("!질문 이미지 생성해줘", Some(Command::DrawImageTip)),
    (
        "!질문 이미지 생성 귀여운 고양이",
        Some(Command::DrawImage("귀여운 고양이")),
    ),
    (
        "!질문 이미지 생성해줘 귀여운 고양이",
        Some(Command::DrawImage("귀여운 고양이")),
    ),
    (
        "!질문 이미지 생성해 줘 귀여운 고양이",
        Some(Command::DrawImage("귀여운 고양이")),
    ),
    ("!질문 이미지 만들어 줘", Some(Command::DrawImageTip)),
    (
        "!질문 그림 귀여운 고양이",
        Some(Command::DrawImage("귀여운 고양이")),
    ),
    (
        "!질문 그려줘 해질녘 바다 위 등대",
        Some(Command::DrawImage("해질녘 바다 위 등대")),
    ),
    (
        "!질문 그림(수정) 표정을 밝게 바꿔줘",
        Some(Command::Ask("그림(수정) 표정을 밝게 바꿔줘")),
    ),
    ("!질문 그림", Some(Command::DrawImageTip)),
    (
        "!질문 이 사진의 핵심만 알려줘",
        Some(Command::Ask("이 사진의 핵심만 알려줘")),
    ),
    (
        "!질문 스크린샷 오류 원인 알려줘",
        Some(Command::Ask("스크린샷 오류 원인 알려줘")),
    ),
    (
        "!질문 이미지 생성 모델 차이를 설명해줘",
        Some(Command::Ask("이미지 생성 모델 차이를 설명해줘")),
    ),
    (
        "!질문 이미지 생성 모델 알려줘",
        Some(Command::Ask("이미지 생성 모델 알려줘")),
    ),
    (
        "!질문 이미지 생성 모델과 비전 모델 차이는?",
        Some(Command::Ask("이미지 생성 모델과 비전 모델 차이는?")),
    ),
    (
        "!질문 이미지 생성모델 알려줘",
        Some(Command::AskImage("생성모델 알려줘")),
    ),
    ("!질문 사진 생성 모델", Some(Command::AskImage("생성 모델"))),
];

const PERSONA: &[Case] = &[
    ("!질문 페르소나", Some(Command::PersonaStatus)),
    ("!질문 페르소나 ", Some(Command::PersonaStatus)),
    ("!질문 페르소나 미쿠", Some(Command::PersonaSet("미쿠"))),
    ("!질문 페르소나 기본", Some(Command::PersonaSet("기본"))),
    (
        "!질문 페르소나  소스케 ",
        Some(Command::PersonaSet("소스케")),
    ),
    (
        "!질문 페르소나 미쿠 좋아?",
        Some(Command::PersonaSet("미쿠 좋아?")),
    ),
    (
        "!질문 페르소나\n미쿠 어때?",
        Some(Command::PersonaSet("미쿠 어때?")),
    ),
    (
        "!질문 페르소나 이미지 고양이 생성해줘",
        Some(Command::PersonaSet("이미지 고양이 생성해줘")),
    ),
    (
        "!질문 페르소나가 뭐야",
        Some(Command::Ask("페르소나가 뭐야")),
    ),
    (
        "!질문 페르소나설정 미쿠",
        Some(Command::Ask("페르소나설정 미쿠")),
    ),
    (
        "!질문 내 페르소나 알려줘",
        Some(Command::Ask("내 페르소나 알려줘")),
    ),
    ("!질문 쓰레드 켜기", Some(Command::ThreadRepliesOn)),
    ("!질문 스레드 끄기", Some(Command::ThreadRepliesOff)),
    (
        "!질문 이미지 고양이 생성해줘",
        Some(Command::AskImage("고양이 생성해줘")),
    ),
    (
        "!질문 그림 해질녘 등대",
        Some(Command::DrawImage("해질녘 등대")),
    ),
    ("!질문 안녕", Some(Command::Ask("안녕"))),
    ("!질문", Some(Command::AskUsage)),
];

const THREAD_TOGGLES: &[Case] = &[
    ("!질문 쓰레드 켜기", Some(Command::ThreadRepliesOn)),
    ("!질문 쓰레드 끄기", Some(Command::ThreadRepliesOff)),
    ("!질문 인쓰레드 켜기", Some(Command::ThreadRepliesOn)),
    ("!질문 인쓰레드 끄기", Some(Command::ThreadRepliesOff)),
    ("!질문 스레드 켜기", Some(Command::ThreadRepliesOn)),
    ("!질문 스레드 끄기 ", Some(Command::ThreadRepliesOff)),
    (
        "!질문 쓰레드 켜기 방법 알려줘",
        Some(Command::Ask("쓰레드 켜기 방법 알려줘")),
    ),
    ("!질문 쓰레드  켜기", Some(Command::Ask("쓰레드  켜기"))),
];

#[test]
fn question_media_intents_route_to_image_and_draw_commands() {
    assert_cases(MEDIA_INTENTS);
}

#[test]
fn question_persona_subcommand_requires_a_word_boundary() {
    assert_cases(PERSONA);
}

#[test]
fn question_thread_toggles_match_only_exact_phrases() {
    assert_cases(THREAD_TOGGLES);
}

#[test]
fn command_rest_requires_a_word_boundary_and_keeps_the_separator() {
    for (raw, command, rest) in [
        ("페르소나", "페르소나", Some("")),
        ("페르소나 미쿠", "페르소나", Some(" 미쿠")),
        ("페르소나  소스케", "페르소나", Some("  소스케")),
        ("페르소나가 뭐야", "페르소나", None),
        ("페르소나설정 미쿠", "페르소나", None),
        ("쓰레드 켜기", "페르소나", None),
        (
            "생성해 줘\u{3000}고양이",
            "생성해 줘",
            Some("\u{3000}고양이"),
        ),
    ] {
        assert_eq!(command_rest(raw, command), rest, "{raw:?} {command:?}");
    }
}
