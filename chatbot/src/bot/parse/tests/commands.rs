use super::{Case, assert_cases};
use crate::bot::parse::{Command, is_draw_work};

const DRAW: &[Case] = &[
    (
        "!그림 귀여운 고양이",
        Some(Command::DrawImage("귀여운 고양이")),
    ),
    ("!그림", Some(Command::DrawImageTip)),
    ("!그림   ", Some(Command::DrawImageTip)),
    ("!그림자", None),
    (
        "!그림 a beautiful sunset over the ocean",
        Some(Command::DrawImage("a beautiful sunset over the ocean")),
    ),
    ("!그림(수정) 배경을 밤하늘로 바꿔줘", None),
    ("!그림(수정)", None),
];

const LOOKUPS: &[Case] = &[
    ("!프로필", Some(Command::ProfileTip)),
    ("!프로필 1234567890", Some(Command::Profile("1234567890"))),
    ("!프로필조회", None),
    ("!누구", Some(Command::WhoTip)),
    (
        "!누구 하지만 3연속 바꾸기는",
        Some(Command::Who("하지만 3연속 바꾸기는")),
    ),
    ("!누구세요", None),
    ("!닉검색", Some(Command::NickSearchTip)),
    ("!닉검색 거쳐간닉", Some(Command::NickSearch("거쳐간닉"))),
    ("!닉검색어", None),
    ("!고정닉", Some(Command::DesignatedList)),
    ("!고정닉   ", Some(Command::DesignatedList)),
    (
        "!고정닉 거쳐간닉",
        Some(Command::DesignatedSearch("거쳐간닉")),
    ),
    ("!고정닉네임", None),
    ("!룸아이디", Some(Command::RoomId)),
    ("!룸아이디   ", Some(Command::RoomId)),
    ("!룸아이디 다른방", None),
    ("!룸아이디조회", None),
    ("!내아이디", Some(Command::UserId)),
    ("!내아이디   ", Some(Command::UserId)),
    ("!내아이디 다른사람", None),
    ("!내아이디조회", None),
];

const UTILITIES: &[Case] = &[
    ("!질문 hello", Some(Command::Ask("hello"))),
    ("!질문", Some(Command::AskUsage)),
    ("!도움", Some(Command::AskUsage)),
    ("!도움 질문", Some(Command::AskUsage)),
    ("!도움 질문 텍스트", Some(Command::AskUsageText)),
    ("!도움 그림", None),
    ("!질문hello", None),
    (
        "!질문 reset my session",
        Some(Command::Ask("reset my session")),
    ),
    ("!리셋", Some(Command::Reset)),
    ("!리셋   ", Some(Command::Reset)),
    ("!리셋 invalid", None),
    ("!리셋now", None),
    ("!한강", Some(Command::Hangang)),
    ("!한강 ", Some(Command::Hangang)),
    ("!한강 수온 알려줘", Some(Command::Hangang)),
    ("!한강물온도", None),
    ("!주식 삼성전자", Some(Command::Stock("삼성전자"))),
    ("!주식  iren ", Some(Command::Stock("iren"))),
    ("!주식", Some(Command::StockTip)),
    ("!주식시장 삼성전자", None),
    ("!요약", Some(Command::ChatSummary)),
    ("!요약   ", Some(Command::ChatSummary)),
    ("!요약 10", None),
    ("!채팅량", Some(Command::ChatVolume)),
    ("!채팅량   ", Some(Command::ChatVolume)),
    ("!채팅량 30일", None),
    ("!채팅 @홍길동", Some(Command::ChatStats("@홍길동"))),
    ("!채팅", Some(Command::ChatStats(""))),
    ("!채팅통계 @홍길동", None),
    ("!변환", Some(Command::ConvertTip)),
    ("!변환   ", Some(Command::ConvertTip)),
    (
        "!변환 # 제목\n**굵게**",
        Some(Command::Convert("# 제목\n**굵게**")),
    ),
    ("!변환하기", None),
];

const REJECTED: &[&str] = &[
    "!관리자상태",
    "!어드민 상태",
    "!커스텀 show",
    "!ASK hello",
    " !질문 hello",
    "hello",
    "",
    "!",
    "！질문 hello",
    "!이미지",
    "!이미지 이 사진 뭐야?",
    "!이미지 고양이",
    "!모델",
    "!모델 gpt-5.6-luna",
    "!모델 claude-sonnet-5-5",
    "!모델 리셋",
    "!모델설정",
    "!온도 0.7",
    "!온도 리셋",
    "!온도설정",
    "!스킬",
    "!스킬 hololive",
    "!스킬 hololive 지금 방송 중인 멤버 알려줘",
];

const SESSIONS: &[Case] = &[
    ("!세션", Some(Command::SessionList)),
    ("!세션   ", Some(Command::SessionList)),
    ("!세션 1", Some(Command::SessionLoad("1"))),
    ("!세션  007 ", Some(Command::SessionLoad("007"))),
    ("!세션 삭제 1 2 3", Some(Command::SessionDelete("1 2 3"))),
    ("!세션 삭제", Some(Command::SessionDelete(""))),
    ("!세션 핀 3", Some(Command::SessionPin("3"))),
    ("!세션 핀해제 3", Some(Command::SessionUnpin("3"))),
    ("!세션 새로", Some(Command::SessionNew)),
    ("!세션 새로 ", Some(Command::SessionNew)),
    ("!세션 새로 x", None),
    ("!세션 gemini-3.1-pro-preview", None),
    ("!세션 1 2", None),
    ("!세션 ０１", None),
    ("!세션목록", None),
];

#[test]
fn draw_command_requires_a_word_boundary_and_trims_the_prompt() {
    assert_cases(DRAW);
}

#[test]
fn lookup_commands_take_trimmed_arguments_or_show_tips() {
    assert_cases(LOOKUPS);
}

#[test]
fn utility_commands_match_their_argument_rules() {
    assert_cases(UTILITIES);
}

#[test]
fn removed_and_unknown_commands_are_rejected() {
    for input in REJECTED {
        assert_eq!(Command::parse(input), None, "{input:?}");
    }
}

#[test]
fn session_subcommands_parse_numbers_and_keywords() {
    assert_cases(SESSIONS);
}

#[test]
fn who_accepts_unicode_whitespace_boundaries() {
    for separator in [
        " ", "\t", "\n", "\r\n", "\u{a0}", "\u{1680}", "\u{2000}", "\u{2003}", "\u{202f}",
        "\u{205f}", "\u{3000}",
    ] {
        assert_eq!(
            Command::parse(&format!("!누구{separator}카푸치노")),
            Some(Command::Who("카푸치노")),
            "{separator:?}"
        );
        assert_eq!(
            Command::parse(&format!("!누구{separator}")),
            Some(Command::WhoTip),
            "{separator:?}"
        );
    }
}

#[test]
fn reset_accepts_only_whitespace_suffixes() {
    for (suffix, accepted) in [
        ("", true),
        (" \t\n", true),
        ("\u{2003}", true),
        ("\u{3000}\u{85}", true),
        (" 모두", false),
        ("\0", false),
        ("\u{fffd}", false),
        ("\n!리셋", false),
        ("\u{200b}", false),
        ("\u{feff}", false),
    ] {
        let want = accepted.then_some(Command::Reset);
        assert_eq!(
            Command::parse(&format!("!리셋{suffix}")),
            want,
            "{suffix:?}"
        );
    }
}

#[test]
fn draw_work_matches_the_command_parser() {
    for (raw, draw) in [
        ("!그림 고양이", true),
        ("!그림\t고양이", true),
        ("!그림\n고양이", true),
        ("!질문 이미지 생성 귀여운 고양이", true),
        ("!질문 그림 귀여운 고양이", true),
        ("!질문 그려줘 해질녘 바다", true),
        ("!그림", false),
        ("!그림   ", false),
        ("!질문 이미지 생성해줘", false),
        ("!질문 그림", false),
        ("!그림자 고양이", false),
        ("!질문 그림을 설명해줘", false),
        ("일반 채팅", false),
        ("", false),
    ] {
        assert_eq!(is_draw_work(raw), draw, "{raw:?}");
        let parsed_draw = matches!(Command::parse(raw), Some(Command::DrawImage(_)));
        assert_eq!(parsed_draw, draw, "{raw:?}");
    }
}

#[test]
fn command_kinds_keep_their_logged_names() {
    for (raw, kind) in [
        ("!질문", "ask_usage"),
        ("!도움 질문 텍스트", "ask_usage_text"),
        ("!질문 안녕", "ask"),
        ("!룸아이디", "room_id"),
        ("!내아이디", "user_id"),
        ("!질문 쓰레드 켜기", "thread_replies_on"),
        ("!질문 쓰레드 끄기", "thread_replies_off"),
        ("!질문 사진 이거", "ask_image"),
        ("!질문 사진", "ask_image_tip"),
        ("!그림 고양이", "draw_image"),
        ("!그림", "draw_image_tip"),
        ("!프로필 1", "profile"),
        ("!프로필", "profile_tip"),
        ("!누구 a", "who"),
        ("!누구", "who_tip"),
        ("!닉검색 a", "nick_search"),
        ("!닉검색", "nick_search_tip"),
        ("!고정닉", "designated_list"),
        ("!고정닉 a", "designated_search"),
        ("!리셋", "reset"),
        ("!관리자", "admin"),
        ("!한강", "hangang"),
        ("!주식 a", "stock"),
        ("!주식", "stock_tip"),
        ("!요약", "chat_summary"),
        ("!채팅량", "chat_volume"),
        ("!채팅", "chat_stats"),
        ("!변환 a", "convert"),
        ("!변환", "convert_tip"),
        ("!세션", "session_list"),
        ("!세션 1", "session_load"),
        ("!세션 새로", "session_new"),
        ("!세션 삭제 1", "session_delete"),
        ("!세션 핀 1", "session_pin"),
        ("!세션 핀해제 1", "session_unpin"),
        ("!질문 페르소나", "persona_status"),
        ("!질문 페르소나 미쿠", "persona_set"),
    ] {
        let parsed = Command::parse(raw).map(|command| command.kind().as_str());
        assert_eq!(parsed, Some(kind), "{raw:?}");
    }
}

#[test]
fn only_text_and_image_questions_are_questions() {
    let questions: Vec<&str> = [
        "!질문 안녕",
        "!질문 사진 이거",
        "!질문 사진",
        "!그림 고양이",
    ]
    .into_iter()
    .filter(|raw| Command::parse(raw).is_some_and(|command| command.kind().is_question()))
    .collect();
    assert_eq!(questions, ["!질문 안녕", "!질문 사진 이거"]);
}

#[test]
fn prompts_are_exposed_only_for_argument_commands() {
    let prompts: Vec<Option<&str>> = [
        "!질문  안녕 ",
        "!채팅",
        "!세션 핀",
        "!세션 12",
        "!질문 페르소나 미쿠",
        "!리셋",
        "!그림",
        "!관리자 상태",
    ]
    .into_iter()
    .map(|raw| Command::parse(raw).and_then(|command| command.prompt()))
    .collect();
    assert_eq!(
        prompts,
        [
            Some("안녕"),
            Some(""),
            Some(""),
            Some("12"),
            Some("미쿠"),
            None,
            None,
            None
        ]
    );
}
