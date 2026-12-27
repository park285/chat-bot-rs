use chatbot_features::irisreply::{
    Confirmed, ConflictCode, FailureClass, QUESTION_REPLY, TransportError, Unconfirmed,
    client_request_id,
};
use chatbot_features::types::{MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_platform::digest::log_ref;
use chatbot_quota::usage::{Answer, Content, Reply, Tokens};
use chatbot_state::testsupport::logs::Logs;
use iris_client::ReplyAcceptedResponse;

use crate::staged::Outgoing;

use super::{Transport, bodies, counter, meta, replies, sent};

fn staged(text: &str, content: Content) -> Reply {
    Reply {
        canonical_message_id: "msg-1".to_owned(),
        user_id: "12345".to_owned(),
        room_id: "505".to_owned(),
        thread_id: String::new(),
        thread_scope: 0,
        client_request_id: "staged-id".to_owned(),
        rich_text: false,
        reply_text: text.to_owned(),
        content,
    }
}

fn answer() -> Content {
    Content::Answer(Box::new(Answer {
        storage_text: String::new(),
        artifact: None,
        tokens: Tokens::default(),
        model: String::new(),
        active_session_id: String::new(),
        session_thread_id: String::new(),
        persona: String::new(),
        image_prompt: false,
    }))
}

#[tokio::test]
async fn catalog_message_failure_is_reported_once() {
    let (logs, _guard) = Logs::capture();
    let replies = replies(Transport::failing([true]));
    let delivered = replies
        .send_message(
            &meta(),
            "bot.errors.already_processing",
            "send_probe_failed",
        )
        .await;
    assert!(!delivered);
    assert_eq!(logs.count("send_probe_failed"), 1);
    assert_eq!(
        bodies(&replies),
        [replies.message("bot.errors.already_processing", &[])]
    );
    assert_eq!(
        Some(sent(&replies)[0].request_id.as_str()),
        client_request_id(&meta(), "reply", 0).as_deref()
    );
}

#[tokio::test]
async fn mention_reply_targets_sender_with_mention_identity() {
    let replies = replies(Transport::default());
    replies
        .send_mention(&meta(), "정식", "send_mention_failed")
        .await;
    let sent = sent(&replies);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].body, "@정식 ");
    assert_eq!(
        Some(sent[0].request_id.as_str()),
        client_request_id(&meta(), "mention", 0).as_deref()
    );
}

#[tokio::test]
async fn notice_reuses_staged_identity() {
    let replies = replies(Transport::default());
    let delivery = replies
        .deliver_staged(
            &meta(),
            &staged("안내", Content::Notice),
            Outgoing::default(),
        )
        .await;
    assert_eq!(delivery, Ok(Confirmed::Fresh));
    let sent = sent(&replies);
    assert_eq!(
        (sent[0].body.as_str(), sent[0].request_id.as_str()),
        ("안내", "staged-id")
    );
}

#[tokio::test]
async fn overlong_answer_is_sent_in_identified_parts() {
    let replies = replies(Transport::default());
    let text = format!("{}\n{}", "가".repeat(7_000), "나".repeat(7_000));
    let delivery = replies
        .deliver_staged(&meta(), &staged(&text, answer()), Outgoing::default())
        .await;
    assert_eq!(delivery, Ok(Confirmed::Fresh));
    let seed = MessageContext {
        canonical_message_id: "msg-1".to_owned(),
        ..MessageContext::default()
    };
    let ids: Vec<String> = sent(&replies)
        .into_iter()
        .map(|sent| sent.request_id)
        .collect();
    assert_eq!(
        ids,
        [
            client_request_id(&seed, "answer-part", 0).unwrap_or_default(),
            client_request_id(&seed, "answer-part", 1).unwrap_or_default()
        ]
    );
    assert_eq!(
        counter(replies.metrics(), "chat_bot_bot_answer_replies_total"),
        1
    );
}

#[tokio::test]
async fn failed_part_stops_delivery_and_counts_one_failure() {
    let (logs, _guard) = Logs::capture();
    let replies = replies(Transport::failing([false, true]));
    let text = ["가".repeat(7_000), "나".repeat(7_000), "다".repeat(7_000)].join("\n");
    let delivery = replies
        .deliver_staged(&meta(), &staged(&text, answer()), Outgoing::default())
        .await;
    assert_eq!(delivery, Err(Unconfirmed::Unknown));
    assert_eq!(sent(&replies).len(), 2);
    assert_eq!(
        counter(replies.metrics(), "chat_bot_bot_reply_failures_total"),
        1
    );
    assert_eq!(
        counter(replies.metrics(), "chat_bot_bot_answer_replies_total"),
        0
    );
    assert_eq!(logs.count("send_answer_failed"), 1);
    assert_eq!(
        logs.field("send_answer_failed", "delivery_outcome"),
        "permanent"
    );
    assert_eq!(logs.field("send_answer_failed", "part_index"), "1");
    let id = &sent(&replies)[1].request_id;
    assert_eq!(logs.field("send_answer_failed", "reply_ref"), log_ref(id));
    logs.assert_absent(&[id, "rejected by fake transport"]);
}

fn accepted(state: &str) -> ReplyAcceptedResponse {
    let mut response = ReplyAcceptedResponse::default();
    response.success = true;
    response.delivery = state.to_owned();
    response.request_id = "opaque-iris-request".to_owned();
    response
}

#[tokio::test]
async fn answer_failures_correlate_with_admission_without_exposing_ids_or_detail() {
    for (state, cause, expected) in [
        ("failed", "failed", Unconfirmed::NotSent),
        ("outcome_unknown", "outcome_unknown", Unconfirmed::Unknown),
        ("queued", "status", Unconfirmed::Unknown),
    ] {
        let (logs, _guard) = Logs::capture();
        let transport = Transport::default();
        transport.script().responses.push_back(Ok(accepted(state)));
        let replies = replies(transport);
        let mut reply = staged("private body", answer());
        reply.client_request_id = " staged-id ".to_owned();
        let result = QUESTION_REPLY
            .scope(
                (),
                replies.deliver_staged(&meta(), &reply, Outgoing::default()),
            )
            .await;
        assert_eq!(result, Err(expected));
        let event = "send_answer_failed";
        assert_eq!(logs.field(event, "phase"), "iris_confirmation");
        assert_eq!(logs.field(event, "failure_class"), cause);
        assert_eq!(logs.field(event, "delivery_outcome"), expected.as_str());
        let reference = logs.field(event, "reply_ref");
        assert_eq!(reference, log_ref("staged-id"));
        assert_eq!(reference, logs.field("iris_reply_admitted", "reply_ref"));
        logs.assert_absent(&[
            "opaque-iris-request",
            "staged-id",
            "private body",
            "rejected by fake transport",
        ]);
    }
}

#[tokio::test]
async fn an_identity_conflict_is_distinct_from_an_ambiguous_admission() {
    let (logs, _guard) = Logs::capture();
    let transport = Transport::default();
    transport
        .script()
        .responses
        .push_back(Err(TransportError::new(
            FailureClass {
                conflict: Some(ConflictCode::PayloadMismatch),
                permanent: true,
                ..FailureClass::default()
            },
            "private conflict detail",
        )));
    let result = replies(transport)
        .deliver_staged(&meta(), &staged("reply", answer()), Outgoing::default())
        .await;
    assert_eq!(result, Err(Unconfirmed::Conflict));
    assert_eq!(logs.field("send_answer_failed", "phase"), "iris_admission");
    assert_eq!(
        logs.field("send_answer_failed", "delivery_outcome"),
        "conflict"
    );
    logs.assert_absent(&["staged-id", "private conflict detail"]);
}

#[tokio::test]
async fn a_failed_second_part_does_not_make_the_whole_answer_replayable() {
    let (logs, _guard) = Logs::capture();
    let transport = Transport::default();
    transport
        .script()
        .responses
        .extend([Ok(accepted("handoff_completed")), Ok(accepted("failed"))]);
    let replies = replies(transport);
    let text = ["가".repeat(7_000), "나".repeat(7_000), "다".repeat(7_000)].join("\n");
    let result = replies
        .deliver_staged(&meta(), &staged(&text, answer()), Outgoing::default())
        .await;
    assert_eq!(result, Err(Unconfirmed::Unknown));
    assert_eq!(sent(&replies).len(), 2);
    assert_eq!(
        logs.field("send_answer_failed", "delivery_outcome"),
        "not_sent"
    );
    assert_eq!(logs.field("send_answer_failed", "part_index"), "1");
}

#[tokio::test]
async fn failed_command_reply_is_logged_without_counting_a_stored_answer_failure() {
    let (logs, _guard) = Logs::capture();
    let replies = replies(Transport::failing([true]));
    let delivered = replies
        .send_reply_with_policy(&meta(), "안내", ReplyPolicy::new("send_probe_failed"))
        .await;
    assert!(!delivered);
    assert_eq!(logs.count("send_probe_failed"), 1);
    assert_eq!(
        counter(replies.metrics(), "chat_bot_bot_reply_failures_total"),
        0
    );
}

#[tokio::test]
async fn split_reply_without_canonical_identity_is_refused() {
    let replies = replies(Transport::default());
    let mut reply = staged(&"가".repeat(9_000), answer());
    reply.canonical_message_id.clear();
    let delivery = replies
        .deliver_staged(&meta(), &reply, Outgoing::default())
        .await;
    assert_eq!(delivery, Err(Unconfirmed::Unknown));
    assert_eq!(sent(&replies), Vec::new());
}
