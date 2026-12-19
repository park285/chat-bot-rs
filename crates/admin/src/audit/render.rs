use super::ListPage;

pub fn render_chat(page: &ListPage) -> String {
    let header = format!(
        "관리자 감사: returned={} total={} hasMore={}",
        page.items.len(),
        page.total_count,
        page.has_more
    );
    let items = page.items.iter().enumerate().map(|(index, item)| {
        format!(
            "{}. {} {} admin={} room={} thread={} user={}",
            index + 1,
            item.created_at,
            item.action,
            item.admin_user_id,
            item.room_id,
            item.thread_id,
            item.user_id
        )
    });
    let cursor = page
        .next_cursor
        .iter()
        .map(|cursor| format!("nextCursor={cursor}"));
    std::iter::once(header)
        .chain(items)
        .chain(cursor)
        .collect::<Vec<_>>()
        .join("\n")
}
