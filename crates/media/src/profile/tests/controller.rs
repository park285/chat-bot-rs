use super::{Canned, Media, ROOM, controller};
use chatbot_features::types::{IncomingMentionTarget, MessageContext};

fn profile_request() -> MessageContext {
    MessageContext {
        room_id: ROOM.to_owned(),
        user_id: "requester-1".to_owned(),
        thread_id: "556".to_owned(),
        mentions: vec![IncomingMentionTarget {
            user_id: "5".to_owned(),
            nickname: "닉".to_owned(),
            at: vec![0],
            len: 1,
        }],
        ..MessageContext::default()
    }
}

async fn profile_with_url(url: &str) -> (Vec<String>, Vec<String>, usize) {
    let lookup = Canned {
        image_url: Some(url.to_owned()),
        ..Canned::default()
    };
    let controller = controller(Media::Bytes(16), lookup);
    controller.profile(&profile_request(), "@닉").await;
    let runtime = &controller.runtime;
    (runtime.downloads(), runtime.replies(), runtime.images())
}

#[tokio::test]
async fn profile_image_url_is_trimmed_before_download() {
    let (downloads, replies, images) =
        profile_with_url(" https://img.example.invalid/p.png ").await;
    assert_eq!(downloads, ["https://img.example.invalid/p.png"]);
    assert_eq!(replies, Vec::<String>::new());
    assert_eq!(images, 1);
}

#[tokio::test]
async fn blank_profile_image_url_is_a_download_failure_without_a_request() {
    let (downloads, replies, images) = profile_with_url("  ").await;
    assert_eq!(downloads, Vec::<String>::new());
    assert_eq!(replies, ["profile download failed"]);
    assert_eq!(images, 0);
}

#[tokio::test]
async fn an_ambiguous_image_or_a_pending_retry_never_suggests_resending() {
    use chatbot_inbox::Outcome;
    for outcome in [Outcome::Unknown, Outcome::Failed, Outcome::Permanent] {
        let lookup = Canned {
            image_url: Some("https://img.example.invalid/p.png".to_owned()),
            ..Canned::default()
        };
        let mut handle = controller(Media::Bytes(16), lookup);
        handle.runtime.image_outcome = outcome;
        handle.profile(&profile_request(), "@닉").await;
        assert_eq!(handle.runtime.images(), 1);
        let expected: Vec<_> = (outcome == Outcome::Permanent)
            .then_some("profile image send failed")
            .into_iter()
            .collect();
        assert_eq!(handle.runtime.replies(), expected);
    }
}
