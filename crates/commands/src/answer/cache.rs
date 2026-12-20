use chatbot_features::types::MessageContext;

pub const SHARED_PROMPT_CACHE_KEY: &str = "kakao:v3";

pub fn prompt_cache_key(context: &MessageContext) -> &'static str {
    let scoped = [
        context.active_session_id.trim(),
        context.room_id.trim(),
        context.session_thread_key().unwrap_or_default(),
        context.user_id.trim(),
    ]
    .iter()
    .any(|part| !part.is_empty());
    if scoped { SHARED_PROMPT_CACHE_KEY } else { "" }
}
