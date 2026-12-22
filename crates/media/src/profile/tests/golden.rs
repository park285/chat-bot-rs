use crate::profile::{HistoryEntry, display_nickname, latest_nickname};

#[test]
fn profile_display_and_latest_nickname_normalize_history() {
    assert_eq!(display_nickname("  민수  "), "민수");
    assert_eq!(display_nickname("   "), "");
    let history = vec![
        HistoryEntry {
            old_nickname: "중간".to_owned(),
            new_nickname: "최신".to_owned(),
            timestamp: 200,
        },
        HistoryEntry {
            old_nickname: "초기".to_owned(),
            new_nickname: "중간".to_owned(),
            timestamp: 100,
        },
    ];
    assert_eq!(latest_nickname(&history), "최신");
}
