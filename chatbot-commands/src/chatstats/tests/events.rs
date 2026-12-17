use iris_client::RoomEventRecord;

use crate::chatstats::{KstDay, MissingEventTime, Tally, is_chat_message, is_file_event};

const SEPT_27_15H_KST_MS: i64 = 1_790_488_800_000;

fn record(id: i64, event_type: &str, payload: &str, created_at_ms: i64) -> RoomEventRecord {
    let mut item = RoomEventRecord::default();
    item.id = id;
    item.user_id = 7;
    item.event_type = event_type.to_owned();
    item.payload = payload.to_owned();
    item.created_at_ms = created_at_ms;
    item
}

fn tally(records: &[RoomEventRecord], now_ms: i64) -> Result<Tally, MissingEventTime> {
    let today = KstDay::of_unix_ms(now_ms);
    let mut tally = Tally::default();
    for record in records {
        tally.record(record, 7, today)?;
    }
    Ok(tally)
}

#[test]
fn aggregation_reads_record_time_and_type_only() {
    let records = [record(
        1,
        "1",
        r#"{"text":"hello","type":"photo","createdAt":1,"timestamp":1}"#,
        SEPT_27_15H_KST_MS,
    )];
    let tally = tally(&records, SEPT_27_15H_KST_MS).expect("aggregate");
    assert_eq!(tally.today.messages, 1);
    assert_eq!(tally.today.chars, 5);
    assert_eq!(tally.today.files, 0);
    assert_eq!(tally.hourly[15], 1);
    assert_eq!(tally.weekday[0], 1);
}

#[test]
fn aggregation_skips_untyped_and_foreign_records() {
    let mut foreign = record(4, "1", r#"{"text":"other"}"#, SEPT_27_15H_KST_MS);
    foreign.user_id = 8;
    let records = [
        record(1, "1", r#"{"text":"hello","type":"1"}"#, SEPT_27_15H_KST_MS),
        record(2, "", r#"{"text":"x","type":null}"#, SEPT_27_15H_KST_MS),
        record(3, " ", r#"{"text":"guess","type":"1"}"#, SEPT_27_15H_KST_MS),
        foreign,
        record(5, "member_nickname_updated", "{}", 0),
    ];
    let tally = tally(&records, SEPT_27_15H_KST_MS).expect("aggregate");
    assert_eq!((tally.total.messages, tally.today.messages), (1, 1));
}

#[test]
fn aggregation_rejects_chat_records_without_time() {
    let records = [record(
        3,
        "1",
        r#"{"text":"x","createdAt":1778226335000}"#,
        0,
    )];
    let error = tally(&records, SEPT_27_15H_KST_MS).expect_err("missing time");
    assert_eq!(error, MissingEventTime { event_id: 3 });
    assert_eq!(
        error.to_string(),
        "room event 3: room event createdAtMs is missing"
    );
}

#[test]
fn today_and_hours_follow_kst_boundaries() {
    let midnight_kst_ms = 1_790_434_800_000;
    let records = [
        record(1, "text", "{}", midnight_kst_ms - 1),
        record(2, "text", "{}", midnight_kst_ms),
    ];
    let tally = tally(&records, midnight_kst_ms + 3_600_000).expect("aggregate");
    assert_eq!(tally.today.messages, 1);
    assert_eq!((tally.hourly[23], tally.hourly[0]), (1, 1));
    assert_eq!((tally.weekday[6], tally.weekday[0]), (1, 1));
}

#[test]
fn files_need_a_file_type_and_an_attachment() {
    assert!(is_file_event(" PHOTO ", Some("a.jpg")));
    assert!(is_file_event("27", Some("x")));
    assert!(!is_file_event("photo", Some("  ")));
    assert!(!is_file_event("photo", None));
    assert!(!is_file_event("text", Some("x")));
    assert!(is_chat_message("0042") && is_chat_message(" Emoticon "));
    assert!(!is_chat_message("4a") && !is_chat_message("member_joined"));
}

#[test]
fn payload_text_counts_trimmed_characters_and_rejects_malformed_json() {
    let records = [
        record(
            1,
            "photo",
            r#"{"text":"  가나다  ","attachment":"a.jpg"}"#,
            SEPT_27_15H_KST_MS,
        ),
        record(
            2,
            "photo",
            r#"{"text":"ab","text":"cd","attachment":"a.jpg"}"#,
            SEPT_27_15H_KST_MS,
        ),
        record(3, "text", r#"["not an object"]"#, SEPT_27_15H_KST_MS),
        record(4, "text", r#"{"text":7}"#, SEPT_27_15H_KST_MS),
        record(
            5,
            "photo",
            r#"{"Text":"xyz","attachment":null}"#,
            SEPT_27_15H_KST_MS,
        ),
    ];
    let tally = tally(&records, SEPT_27_15H_KST_MS).expect("aggregate");
    assert_eq!(tally.total.messages, 5);
    assert_eq!(tally.total.chars, 3);
    assert_eq!(tally.total.files, 1);
}
