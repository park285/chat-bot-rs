use std::cmp::Reverse;
use std::fmt::{self, Write as _};
use std::num::NonZeroU32;

use chatbot_platform::plaintext::display_name;
use iris_client::{MemberStats, QueryMemberStatsRequest, StatsResponse};

pub const TOP_MEMBERS: usize = 10;

const PERIOD: &str = "7d";
const HEADING: &str = "최근 7일 채팅량 Top 10\n";
const NO_MESSAGES: &str = "최근 7일 채팅량 Top 10\n\n집계된 채팅이 없습니다.";

pub fn member_stats_request(chat_id: i64) -> QueryMemberStatsRequest {
    let mut request = QueryMemberStatsRequest::new(chat_id).with_period(PERIOD);
    if let Some(limit) = NonZeroU32::new(u32::try_from(TOP_MEMBERS).unwrap_or(u32::MAX)) {
        request = request.with_limit(limit);
    }
    request
}

pub fn render_volume(response: &StatsResponse) -> String {
    if response.top_members.is_empty() {
        return NO_MESSAGES.to_owned();
    }
    let mut ranked: Vec<&MemberStats> = response.top_members.iter().collect();
    ranked.sort_by_key(|member| Reverse(member.message_count));
    ranked.truncate(TOP_MEMBERS);
    let mut out = String::from(HEADING);
    write_ranking(&mut out, response, &ranked).expect("writing to a String cannot fail");
    out
}

fn write_ranking(
    out: &mut String,
    response: &StatsResponse,
    ranked: &[&MemberStats],
) -> fmt::Result {
    writeln!(
        out,
        "총 {}건 · 참여 {}명\n",
        response.total_messages, response.active_members
    )?;
    for (index, member) in ranked.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        write!(
            out,
            "{}. {} - {}건",
            index + 1,
            member_name(member),
            member.message_count
        )?;
    }
    Ok(())
}

fn member_name(member: &MemberStats) -> String {
    member
        .nickname
        .as_deref()
        .map(display_name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("user:{}", member.user_id))
}
