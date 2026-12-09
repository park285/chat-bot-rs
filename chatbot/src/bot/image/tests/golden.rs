use std::collections::BTreeMap;

use super::scenario::{Case, run};

#[tokio::test]
async fn empty_image_download_fails_closed_and_stops_batch() {
    let case = Case {
        entry: "attached".to_owned(),
        text: "!질문 이미지 이 사진 뭐야?".to_owned(),
        user: "user-1".to_owned(),
        sources: vec![
            "url:https://dn-m.talk.kakao.com/talkm/first.png".to_owned(),
            "url:https://dn-m.talk.kakao.com/talkm/second.png".to_owned(),
        ],
        served: BTreeMap::from([
            (
                "https://dn-m.talk.kakao.com/talkm/first.png".to_owned(),
                "empty".to_owned(),
            ),
            (
                "https://dn-m.talk.kakao.com/talkm/second.png".to_owned(),
                "ok".to_owned(),
            ),
        ]),
        ..Case::default()
    };
    let observed = run(&case).await;
    assert!(observed.handled);
    assert_eq!(observed.replies, vec!["bot.image.download_failed"]);
    assert_eq!(observed.asks.len(), 0);
    assert_eq!(observed.downloads.len(), 1);
}

#[tokio::test]
async fn valid_attached_image_reaches_answer_pipeline() {
    let case = Case {
        entry: "attached".to_owned(),
        text: "!질문 이미지 이 사진 뭐야?".to_owned(),
        user: "user-1".to_owned(),
        sources: vec!["url:https://dn-m.talk.kakao.com/talkm/ok.jpg".to_owned()],
        served: BTreeMap::from([(
            "https://dn-m.talk.kakao.com/talkm/ok.jpg".to_owned(),
            "ok".to_owned(),
        )]),
        ..Case::default()
    };
    let observed = run(&case).await;
    assert!(observed.handled);
    assert_eq!(observed.asks.len(), 1);
    assert_eq!(observed.replies.len(), 0);
}
