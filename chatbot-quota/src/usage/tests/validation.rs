use sqlitedb::WriteOptions;

use super::{Fixture, OUTBOX_ROWS, answer_mut, answer_reply};
use crate::usage::{Error, Tokens};

#[test]
fn billable_tokens_prefer_the_reported_total() {
    let cases = [
        ((9, 100, 200), Some(9)),
        ((0, 4, 5), Some(9)),
        ((0, 0, 0), Some(0)),
        ((0, u64::MAX, 1), None),
    ];
    for ((total, input, output), want) in cases {
        let tokens = Tokens {
            input,
            output,
            total,
            ..Tokens::default()
        };
        assert_eq!(tokens.billable(), want, "{tokens:?}");
    }
}

type Mutation = fn(&mut super::Reply);

#[tokio::test]
async fn staging_rejects_incomplete_replies_before_writing() {
    let fixture = Fixture::open().await;
    let mutations: [Mutation; 6] = [
        |reply| reply.canonical_message_id = " ".to_owned(),
        |reply| reply.user_id = String::new(),
        |reply| reply.reply_text = " \n".to_owned(),
        |reply| reply.thread_scope = -1,
        |reply| answer_mut(reply).tokens.input = u64::MAX,
        |reply| answer_mut(reply).tokens.total = u64::MAX,
    ];
    for (index, mutate) in mutations.into_iter().enumerate() {
        let mut reply = answer_reply("invalid", 0);
        answer_mut(&mut reply).tokens.output = 1;
        mutate(&mut reply);
        let error = fixture.stage(reply).await.expect_err("invalid reply");
        assert!(matches!(error, Error::Invalid(_)), "case {index}: {error}");
    }
    assert_eq!(fixture.scalar::<i64>(OUTBOX_ROWS, "invalid").await, 0);
    fixture.state.close().await;
}

#[tokio::test]
async fn blank_identifiers_are_rejected_without_a_query() {
    let fixture = Fixture::open().await;
    let usage = fixture.repo.daily_usage(" ").await;
    assert!(matches!(usage, Err(Error::Invalid(_))));
    let delivered = fixture
        .repo
        .mark_reply_delivered("", WriteOptions::default())
        .await;
    assert!(matches!(delivered, Err(Error::Invalid(_))));
    assert!(fixture.repo.load_reply(" ").await.expect("load").is_none());
    fixture.state.close().await;
}
