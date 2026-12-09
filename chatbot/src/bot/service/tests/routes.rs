use crate::bot::parse::Command;
use crate::bot::service::dispatch::{
    ChatRoute, CoreRoute, DrawRoute, ImageRoute, ProfileRoute, QuestionRoute, Route, SessionRoute,
};

const fn core_label(route: CoreRoute<'_>) -> &'static str {
    match route {
        CoreRoute::RoomId => "core.room_id",
        CoreRoute::UserId => "core.user_id",
        CoreRoute::ThreadReplies(true) => "core.thread_replies_on",
        CoreRoute::ThreadReplies(false) => "core.thread_replies_off",
        CoreRoute::PersonaStatus => "core.persona_status",
        CoreRoute::PersonaSet(_) => "core.persona_set",
        CoreRoute::Hangang => "core.hangang",
        CoreRoute::Emoticon(_) => "core.emoticon",
        CoreRoute::Convert(_) => "core.convert",
        CoreRoute::ConvertUsage => "core.convert_usage",
        CoreRoute::Stock(_) => "core.stock",
    }
}

const fn named_label(route: &Route<'_>) -> &'static str {
    match route {
        Route::Profile(ProfileRoute::Profile(_)) => "profile.profile",
        Route::Profile(ProfileRoute::ProfileUsage) => "profile.profile_usage",
        Route::Profile(ProfileRoute::Who(_)) => "profile.who",
        Route::Profile(ProfileRoute::WhoUsage) => "profile.who_usage",
        Route::Profile(ProfileRoute::NickSearch(_)) => "profile.nick_search",
        Route::Profile(ProfileRoute::NickSearchUsage) => "profile.nick_search_usage",
        Route::Profile(ProfileRoute::DesignatedList) => "profile.designated_list",
        Route::Profile(ProfileRoute::DesignatedSearch(_)) => "profile.designated_search",
        Route::Session(SessionRoute::Reset) => "session.reset",
        Route::Session(SessionRoute::List) => "session.list",
        Route::Session(SessionRoute::Load(_)) => "session.load",
        Route::Session(SessionRoute::New) => "session.new",
        Route::Session(SessionRoute::Delete(_)) => "session.delete",
        Route::Session(SessionRoute::Pin(_)) => "session.pin",
        Route::Session(SessionRoute::Unpin(_)) => "session.unpin",
        _ => "",
    }
}

fn label(route: &Route<'_>) -> &'static str {
    match route {
        Route::Question(QuestionRoute::Ask) => "question.ask",
        Route::Question(QuestionRoute::Usage { text_only: false }) => "question.usage",
        Route::Question(QuestionRoute::Usage { text_only: true }) => "question.usage_text",
        Route::Core(core) => core_label(*core),
        Route::Image(ImageRoute::Ask) => "image.ask",
        Route::Image(ImageRoute::Usage) => "image.usage",
        Route::Draw(DrawRoute::Create(_)) => "draw.create",
        Route::Draw(DrawRoute::Usage) => "draw.usage",
        Route::Chat(ChatRoute::Summary) => "chat.summary",
        Route::Chat(ChatRoute::Volume) => "chat.volume",
        Route::Chat(ChatRoute::Stats(_)) => "chat.stats",
        Route::Admin(_) => "admin",
        named => named_label(named),
    }
}

#[test]
fn command_dispatch_routes_every_command_family_and_ignores_plain_chat() {
    let cases = [
        ("!질문 오늘 날씨", Some("question.ask"), "오늘 날씨"),
        ("!질문", Some("question.usage"), ""),
        ("!도움 질문 텍스트", Some("question.usage_text"), ""),
        ("!룸아이디", Some("core.room_id"), ""),
        ("!내아이디", Some("core.user_id"), ""),
        ("!질문 스레드 켜기", Some("core.thread_replies_on"), ""),
        ("!질문 스레드 끄기", Some("core.thread_replies_off"), ""),
        ("!질문 페르소나", Some("core.persona_status"), ""),
        ("!질문 페르소나 미쿠", Some("core.persona_set"), "미쿠"),
        ("!한강", Some("core.hangang"), ""),
        ("!변환 # 제목", Some("core.convert"), "# 제목"),
        ("!변환", Some("core.convert_usage"), ""),
        ("!주식 삼성전자", Some("core.stock"), "삼성전자"),
        ("!그림 고양이", Some("draw.create"), "고양이"),
        ("!그림", Some("draw.usage"), ""),
        ("!프로필 1234", Some("profile.profile"), "1234"),
        ("!프로필", Some("profile.profile_usage"), ""),
        ("!누구 민수", Some("profile.who"), "민수"),
        ("!누구", Some("profile.who_usage"), ""),
        ("!닉검색 민수", Some("profile.nick_search"), "민수"),
        ("!닉검색", Some("profile.nick_search_usage"), ""),
        ("!고정닉", Some("profile.designated_list"), ""),
        ("!고정닉 민수", Some("profile.designated_search"), "민수"),
        ("!세션", Some("session.list"), ""),
        ("!세션 1", Some("session.load"), "1"),
        ("!세션 새로", Some("session.new"), ""),
        ("!리셋", Some("session.reset"), ""),
        ("!요약", Some("chat.summary"), ""),
        ("!채팅량", Some("chat.volume"), ""),
        ("!채팅 @민수", Some("chat.stats"), "@민수"),
        ("!관리자 상태", Some("admin"), ""),
        ("일반 대화 메시지", None, ""),
    ];
    for (text, want_handler, want_prompt) in cases {
        let command = Command::parse(text);
        let prompt = command
            .as_ref()
            .and_then(Command::prompt)
            .unwrap_or_default();
        let route = command.and_then(Route::of);
        let got = route.as_ref().map(label);
        assert_eq!(got, want_handler, "{text:?}");
        if want_handler.is_some() {
            assert_eq!(prompt, want_prompt, "{text:?}");
        }
    }
}
