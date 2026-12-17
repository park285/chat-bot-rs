use chatbot_features::irisreply::client_request_id;
use chatbot_features::profile::Lookup;
use chatbot_features::types::{MentionTarget, ReplyAddress, ReplyCommand};
use chatbot_platform::plaintext::strip_bidi_controls;

use super::reply::reply_command;

const ANONYMOUS_NICKNAME: &str = "사용자";
const MENTION_SEPARATOR: &str = "\n\n";

pub fn mention_target(meta: &impl ReplyAddress, canonical_nickname: &str) -> Option<MentionTarget> {
    let meta = meta.reply_target();
    let nickname = Some(canonical_nickname.trim())
        .filter(|nickname| !nickname.is_empty())
        .unwrap_or_else(|| meta.sender_name.trim());
    let user_id = meta.user_id.trim();
    if nickname.is_empty() || user_id.is_empty() {
        return None;
    }
    let user_id = user_id.parse::<i64>().ok().filter(|id| *id > 0)?;
    Some(MentionTarget {
        user_id,
        nickname: nickname.to_owned(),
    })
}

fn visible_nickname(target: &MentionTarget) -> String {
    strip_bidi_controls(&target.nickname).trim().to_owned()
}

pub fn mention_reply_command(
    meta: &impl ReplyAddress,
    canonical_nickname: &str,
) -> Option<ReplyCommand> {
    let target = mention_target(meta, canonical_nickname)?;
    let visible = visible_nickname(&target);
    let visible = if visible.is_empty() {
        ANONYMOUS_NICKNAME
    } else {
        visible.as_str()
    };
    Some(ReplyCommand {
        client_request_id: client_request_id(meta, "mention", 0).unwrap_or_default(),
        mention: Some(target),
        ..reply_command(meta, &format!("@{visible} "))
    })
}

pub fn prepare_mentioned_answer(
    meta: &impl ReplyAddress,
    canonical_nickname: &str,
    answer: &str,
) -> String {
    let visible =
        mention_target(meta, canonical_nickname).map_or_default(|target| visible_nickname(&target));
    if visible.is_empty() || visible.contains(['\r', '\n']) {
        return answer.to_owned();
    }
    format!("@{visible}{MENTION_SEPARATOR}{answer}")
}

pub fn mentioned_answer_target(meta: &impl ReplyAddress, answer: &str) -> Option<MentionTarget> {
    let (mention_line, _) = answer.split_once(MENTION_SEPARATOR)?;
    let nickname = mention_line.strip_prefix('@')?;
    if nickname.is_empty() || nickname.contains(['\r', '\n']) {
        return None;
    }
    mention_target(meta, nickname)
}

pub async fn canonical_nickname(lookup: &impl Lookup, meta: &impl ReplyAddress) -> String {
    let meta = meta.reply_target();
    let user_id = meta.user_id.trim();
    let room_id = meta.room_id.trim();
    if user_id.is_empty() || room_id.is_empty() {
        return String::new();
    }
    let Ok(members) = lookup
        .members_by_user_id(room_id, &[user_id.to_owned()])
        .await
    else {
        return String::new();
    };
    members
        .iter()
        .find(|member| member.user_id.trim() == user_id)
        .map_or_default(|member| member.nickname.trim().to_owned())
}
