use std::time::Duration;

use iris_client::EVENT_TYPE_MEMBER_NICKNAME_UPDATED;

use super::super::validation::{ReturnTarget, return_candidate};
use super::super::{Rejection, validate_envelope, validate_items, validate_ready};
use super::{RETURN_LOG, ROOM, TARGET, returning, sample_claim, sample_item};
use crate::bot::mentioninbox::{
    Claim, Item, ItemState, MAX_CLAIM_ITEMS, MAX_MARKDOWN_CHARS, markdown_sha256,
};
use crate::bot::types::{IncomingMessage, MessageContext};

type ClaimEdit = fn(&mut Claim);
type ItemEdit = fn(&mut Item);

fn envelope(edit: ClaimEdit) -> Result<(), Rejection> {
    let mut claim = sample_claim();
    edit(&mut claim);
    validate_envelope(&claim, ROOM, TARGET)
}

#[test]
fn envelope_accepts_the_canonical_claim() {
    assert_eq!(envelope(|_| {}), Ok(()));
    assert_eq!(envelope(|claim| claim.room_id = "0100".to_owned()), Ok(()));
    assert_eq!(
        envelope(|claim| claim.target_user_id = " 20 ".to_owned()),
        Ok(())
    );
}

#[test]
fn envelope_rejects_route_defects() {
    let cases: [(ClaimEdit, Rejection); 7] = [
        (
            |claim| claim.room_id = "101".to_owned(),
            Rejection::RoomMismatch,
        ),
        (
            |claim| claim.room_id = "abc".to_owned(),
            Rejection::RoomMismatch,
        ),
        (
            |claim| claim.target_user_id = " ".to_owned(),
            Rejection::TargetMismatch,
        ),
        (
            |claim| claim.target_user_id = "21".to_owned(),
            Rejection::TargetMismatch,
        ),
        (
            |claim| claim.return_message_id = "02000".to_owned(),
            Rejection::ReplyTargetInvalid,
        ),
        (
            |claim| claim.reply_thread_id = " 2000".to_owned(),
            Rejection::ReplyTargetInvalid,
        ),
        (
            |claim| claim.reply_thread_scope = 1,
            Rejection::ReplyTargetInvalid,
        ),
    ];
    for (edit, want) in cases {
        assert_eq!(envelope(edit), Err(want));
    }
    assert_eq!(
        validate_envelope(&sample_claim(), "101", TARGET),
        Err(Rejection::RoomMismatch)
    );
}

#[test]
fn envelope_rejects_metadata_and_identity_defects() {
    let cases: [(ClaimEdit, Rejection); 4] = [
        (
            |claim| claim.remaining_count = -1,
            Rejection::MetadataInvalid,
        ),
        (|claim| claim.attempts = -1, Rejection::MetadataInvalid),
        (
            |claim| claim.return_message_id = "2001".to_owned(),
            Rejection::IdentityMismatch,
        ),
        (
            |claim| claim.id = "f".repeat(64),
            Rejection::IdentityMismatch,
        ),
    ];
    for (edit, want) in cases {
        assert_eq!(envelope(edit), Err(want));
    }
}

fn ready(edit: ClaimEdit) -> Result<(), Rejection> {
    let mut claim = sample_claim();
    edit(&mut claim);
    validate_ready(&claim)
}

fn rehash(claim: &mut Claim, body: String) {
    claim.body_sha256 = markdown_sha256(&body);
    claim.markdown_body = body;
}

#[test]
fn ready_claim_body_rejections() {
    assert_eq!(ready(|_| {}), Ok(()));
    let cases: [(ClaimEdit, Rejection); 6] = [
        (
            |claim| rehash(claim, String::new()),
            Rejection::BodyNonCanonical,
        ),
        (
            |claim| rehash(claim, " body".to_owned()),
            Rejection::BodyNonCanonical,
        ),
        (
            |claim| rehash(claim, "body\n".to_owned()),
            Rejection::BodyNonCanonical,
        ),
        (
            |claim| rehash(claim, "멘".repeat(MAX_MARKDOWN_CHARS + 1)),
            Rejection::BodyTooLong,
        ),
        (
            |claim| claim.body_sha256 = "0".repeat(64),
            Rejection::BodyIntegrity,
        ),
        (
            |claim| claim.body_sha256.push(' '),
            Rejection::BodyIntegrity,
        ),
    ];
    for (edit, want) in cases {
        assert_eq!(ready(edit), Err(want));
    }
    assert_eq!(
        ready(|claim| rehash(claim, "멘".repeat(MAX_MARKDOWN_CHARS))),
        Ok(())
    );
}

fn items(edit: ItemEdit) -> Result<(), Rejection> {
    let claim = sample_claim();
    let mut items = vec![sample_item(&claim, 1), sample_item(&claim, 2)];
    edit(&mut items[1]);
    validate_items(&claim, &items)
}

#[test]
fn item_rejections_cover_identity_relation_state_and_timeline() {
    assert_eq!(items(|_| {}), Ok(()));
    let cases: [(ItemEdit, Rejection); 10] = [
        (
            |item| item.room_id = "abc".to_owned(),
            Rejection::ItemIdentity,
        ),
        (
            |item| item.room_id = "101".to_owned(),
            Rejection::ItemIdentity,
        ),
        (
            |item| item.source_message_id = "01002".to_owned(),
            Rejection::ItemIdentity,
        ),
        (
            |item| item.target_user_id = "21".to_owned(),
            Rejection::ItemRelation,
        ),
        (
            |item| item.claim_id = "e".repeat(64),
            Rejection::ItemRelation,
        ),
        (
            |item| item.sender_user_id = " ".to_owned(),
            Rejection::ItemState,
        ),
        (|item| item.state = ItemState::Pending, Rejection::ItemState),
        (|item| item.id = 0, Rejection::ItemTimeline),
        (
            |item| item.mentioned_at += Duration::from_hours(1),
            Rejection::ItemTimeline,
        ),
        (|item| item.id = 1, Rejection::DuplicateItem),
    ];
    for (edit, want) in cases {
        assert_eq!(items(edit), Err(want));
    }
}

#[test]
fn item_count_bounds() {
    let claim = sample_claim();
    assert_eq!(validate_items(&claim, &[]), Err(Rejection::ItemCount(0)));
    let too_many: Vec<Item> = (1..=i64::try_from(MAX_CLAIM_ITEMS + 1).expect("count"))
        .map(|id| sample_item(&claim, id))
        .collect();
    assert_eq!(
        validate_items(&claim, &too_many),
        Err(Rejection::ItemCount(MAX_CLAIM_ITEMS + 1))
    );
    assert_eq!(validate_items(&claim, &too_many[1..]), Ok(()));
}

#[test]
fn rejection_messages_are_stable() {
    let cases = [
        (
            Rejection::RoomMismatch,
            "mention digest claim room mismatch",
        ),
        (
            Rejection::ReplyTargetInvalid,
            "mention digest claim reply target is invalid",
        ),
        (
            Rejection::BodyNonCanonical,
            "mention digest body is empty or non-canonical",
        ),
        (
            Rejection::ItemCount(51),
            "mention digest item count 51 is invalid",
        ),
        (
            Rejection::DuplicateItem,
            "mention digest contains a duplicate item",
        ),
    ];
    for (rejection, want) in cases {
        assert_eq!(rejection.to_string(), want);
    }
}

fn target(open_chat: bool) -> ReturnTarget {
    ReturnTarget {
        room_id: ROOM.to_owned(),
        user_id: TARGET.to_owned(),
        open_chat,
    }
}

#[test]
fn return_candidate_uses_message_identity_without_meta() {
    assert_eq!(return_candidate(&returning(), None), Some(target(false)));
    let threaded = IncomingMessage {
        thread_id: RETURN_LOG.to_owned(),
        ..returning()
    };
    assert_eq!(return_candidate(&threaded, None), Some(target(false)));
}

#[test]
fn return_candidate_prefers_meta_and_reads_open_chat() {
    let meta = MessageContext {
        room_id: " 0100 ".to_owned(),
        user_id: " 20 ".to_owned(),
        room_type: "OM".to_owned(),
        ..MessageContext::default()
    };
    assert_eq!(
        return_candidate(&returning(), Some(&meta)),
        Some(target(true))
    );
    let linked = MessageContext {
        room_type: String::new(),
        room_link_id: Some("7".to_owned()),
        ..meta
    };
    assert_eq!(
        return_candidate(&returning(), Some(&linked)),
        Some(target(true))
    );
}

#[test]
fn return_candidate_rejects_ineligible_messages() {
    let cases = [
        IncomingMessage {
            is_mine: true,
            ..returning()
        },
        IncomingMessage {
            message_type: format!(" {EVENT_TYPE_MEMBER_NICKNAME_UPDATED} "),
            ..returning()
        },
        IncomingMessage {
            chat_log_id: "0".to_owned(),
            ..returning()
        },
        IncomingMessage {
            chat_log_id: String::new(),
            ..returning()
        },
        IncomingMessage {
            thread_id: "thread".to_owned(),
            ..returning()
        },
        IncomingMessage {
            room_id: "room".to_owned(),
            ..returning()
        },
        IncomingMessage {
            user_id: " ".to_owned(),
            ..returning()
        },
    ];
    for message in cases {
        assert_eq!(return_candidate(&message, None), None, "{message:?}");
    }
    let meta = MessageContext {
        room_id: ROOM.to_owned(),
        ..MessageContext::default()
    };
    assert_eq!(return_candidate(&returning(), Some(&meta)), None);
}
