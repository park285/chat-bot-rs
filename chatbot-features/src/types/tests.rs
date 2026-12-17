use std::collections::HashSet;

use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};

use super::{
    ExecutionLane, ExecutionPartition, IncomingMentionTarget, IncomingMessage, JobOutcome, KST,
    LockScope, MessageContext, OutboundThread, ReplyMetric, ReplyObserver, ReplyPolicy, date_only,
    kst_date, normalize_string_set, resolve_stored_model,
};

fn utc(year: i32, month: Month, day: u8, hms: (u8, u8, u8)) -> OffsetDateTime {
    let date = Date::from_calendar_date(year, month, day).expect("date");
    let time = Time::from_hms(hms.0, hms.1, hms.2).expect("time");
    PrimitiveDateTime::new(date, time).assume_utc()
}

#[test]
fn session_thread_key_trims_whitespace() {
    for (thread, want) in [
        ("thread-1", Some("thread-1")),
        ("  thread-1  ", Some("thread-1")),
        ("\t\nthread-1\n", Some("thread-1")),
        ("", None),
        ("   ", None),
    ] {
        let context = MessageContext {
            thread_id: thread.to_owned(),
            ..MessageContext::default()
        };
        assert_eq!(context.session_thread_key(), want, "{thread:?}");
    }
}

#[test]
fn grafted_threads_have_no_session_key() {
    let context = MessageContext::from_incoming(&IncomingMessage {
        room_id: " room ".to_owned(),
        chat_log_id: " log-1 ".to_owned(),
        ..IncomingMessage::default()
    });
    assert_eq!(
        (
            context.thread_id.as_str(),
            context.thread_scope,
            context.thread_from_chat_log_graft,
            context.session_thread_key(),
            context.observed_thread_id.as_str(),
        ),
        ("log-1", 2, true, None, "")
    );
}

#[test]
fn from_incoming_trims_identity_and_keeps_partition() {
    let partition = ExecutionPartition::resolve("7", "room", "thread", ExecutionLane::Standard);
    let context = MessageContext::from_incoming(&IncomingMessage {
        room_id: " room ".to_owned(),
        user_id: " 7 ".to_owned(),
        thread_id: " thread ".to_owned(),
        thread_scope: -3,
        sender_name: " 이름 ".to_owned(),
        mentions: vec![IncomingMentionTarget {
            user_id: " 0042 ".to_owned(),
            nickname: " 닉 ".to_owned(),
            at: vec![1],
            len: 2,
        }],
        execution_partition: Some(partition.clone()),
        ..IncomingMessage::default()
    });
    let want = MessageContext {
        room_id: "room".to_owned(),
        user_id: "7".to_owned(),
        thread_id: "thread".to_owned(),
        observed_thread_id: "thread".to_owned(),
        sender_name: "이름".to_owned(),
        mentions: vec![IncomingMentionTarget {
            user_id: "42".to_owned(),
            nickname: "닉".to_owned(),
            at: vec![1],
            len: 2,
        }],
        execution_partition: Some(partition),
        ..MessageContext::default()
    };
    assert_eq!(context, want);
}

#[test]
fn outbound_thread_honours_a_known_disabled_preference() {
    let mut context = MessageContext {
        thread_id: " thread ".to_owned(),
        thread_scope: 2,
        ..MessageContext::default()
    };
    assert_eq!(
        context.outbound_thread(),
        Some(OutboundThread {
            thread_id: Some("thread"),
            scope: 2,
        })
    );
    context.thread_replies = Some(true);
    assert_eq!(
        context.outbound_thread(),
        Some(OutboundThread {
            thread_id: Some("thread"),
            scope: 2,
        })
    );
    context.thread_replies = Some(false);
    assert_eq!(context.outbound_thread(), None);
}

#[test]
fn open_chat_is_detected_by_room_type_prefix_or_link() {
    for (room_type, link, want) in [
        ("OM", "", true),
        (" om ", "", true),
        ("OD", "", true),
        ("MultiChat", "", false),
        ("DirectChat", " ", false),
        ("", "link", true),
        ("", "", false),
    ] {
        let context = MessageContext {
            room_type: room_type.to_owned(),
            room_link_id: MessageContext::trimmed_non_empty(link),
            ..MessageContext::default()
        };
        assert_eq!(context.is_open_chat(), want, "{room_type:?} {link:?}");
    }
}

#[test]
fn kst_is_utc_plus_nine() {
    assert_eq!(KST.whole_seconds(), 9 * 60 * 60);
}

#[test]
fn kst_date_rolls_over_at_fifteen_utc() {
    for (input, want) in [
        (
            utc(2024, Month::March, 15, (23, 30, 0)),
            (2024, Month::March, 16),
        ),
        (
            utc(2024, Month::March, 15, (14, 59, 59)),
            (2024, Month::March, 15),
        ),
        (
            utc(2024, Month::March, 15, (15, 0, 0)),
            (2024, Month::March, 16),
        ),
        (
            utc(2023, Month::December, 31, (23, 30, 0)),
            (2024, Month::January, 1),
        ),
    ] {
        let got = kst_date(input).expect("in range");
        let want = Date::from_calendar_date(want.0, want.1, want.2)
            .expect("date")
            .midnight()
            .assume_offset(KST);
        assert_eq!(got, want);
        assert_eq!(got.offset(), KST);
    }
    let new_year = kst_date(utc(2023, Month::December, 31, (23, 30, 0))).expect("in range");
    assert_eq!(date_only(new_year.date()), "2024-01-01");
}

#[test]
fn kst_conversion_reports_dates_past_the_supported_range() {
    let last = utc(9999, Month::December, 31, (14, 59, 59));
    assert!(kst_date(last).is_some());
    assert_eq!(kst_date(utc(9999, Month::December, 31, (15, 0, 0))), None);
}

#[test]
fn stored_model_is_the_first_non_blank_trimmed_value() {
    assert_eq!(
        resolve_stored_model(["", "   ", "  model  ", "later"]),
        Some("model")
    );
    assert_eq!(resolve_stored_model(["", "  "]), None);
}

#[test]
fn string_sets_drop_blanks_and_trim() {
    assert_eq!(normalize_string_set(Vec::<String>::new()), HashSet::new());
    assert_eq!(normalize_string_set(["", "   "]), HashSet::new());
    assert_eq!(
        normalize_string_set([" a ", "b", "", "a"]),
        HashSet::from(["a".to_owned(), "b".to_owned()])
    );
}

#[test]
fn lock_scopes_keep_their_wire_names() {
    let names = [
        LockScope::Ask,
        LockScope::Image,
        LockScope::Draw,
        LockScope::Summary,
        LockScope::Session,
    ]
    .map(LockScope::as_str);
    assert_eq!(names, ["ask", "image", "draw", "summary", "session"]);
}

struct Recorder(std::cell::RefCell<Vec<ReplyMetric>>);

impl ReplyObserver for Recorder {
    fn observe_reply(&self, metric: ReplyMetric) {
        self.0.borrow_mut().push(metric);
    }
}

#[test]
fn reply_policy_observes_only_configured_outcomes() {
    let recorder = Recorder(std::cell::RefCell::new(Vec::new()));
    let policy = ReplyPolicy {
        request_phase: "help",
        on_success: Some(ReplyMetric::UsageReply),
        ..ReplyPolicy::new("send_help_failed")
    };
    policy.observe(true, &recorder);
    policy.observe(false, &recorder);
    assert_eq!(recorder.0.into_inner(), [ReplyMetric::UsageReply]);
}

#[test]
fn every_pool_outcome_settles_the_inbox_under_the_same_stored_detail() {
    let outcomes = [
        JobOutcome::Success,
        JobOutcome::Rejected,
        JobOutcome::Stale,
        JobOutcome::Panic,
        JobOutcome::Shutdown,
        JobOutcome::Timeout,
        JobOutcome::Canceled,
    ];
    for outcome in outcomes {
        assert_eq!(
            chatbot_state::inbox::Outcome::from(outcome).as_str(),
            outcome.as_str()
        );
    }
}
