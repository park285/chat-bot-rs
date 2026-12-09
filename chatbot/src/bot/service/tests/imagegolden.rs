use super::fixture::{Fixture, ROOM, Setup, locked};
use crate::bot::service::access::AccessLists;
use crate::bot::service::scope::Attribution;
use crate::bot::types::IncomingMessage;
use crate::inbox::Processing;
use crate::platform::irisroute::OBSERVER;

const BANNED_USER: &str = "666";

fn message(id: &str, user_id: &str, text: &str, route: &str) -> IncomingMessage {
    IncomingMessage {
        text: text.to_owned(),
        route: route.to_owned(),
        room_id: ROOM.to_owned(),
        user_id: user_id.to_owned(),
        sender_name: "보낸이".to_owned(),
        chat_log_id: format!("{id}0"),
        message_id: format!("message-{id}"),
        canonical_message_id: format!("canonical-{id}"),
        source_generation_id: Some(3),
        raw_source_log_id: Some(2),
        source_log_id: id.parse().ok(),
        ..IncomingMessage::default()
    }
}

#[tokio::test]
async fn image_dispatch_blocks_banned_users_and_observes_observer_route() {
    let none: [&str; 0] = [];
    let fixture = Fixture::start(Setup {
        access: AccessLists::new(&[BANNED_USER], &none, &none, &none),
        ..Setup::default()
    })
    .await;

    let banned = message("1", BANNED_USER, "!질문 사진 설명해줘", "");
    fixture
        .service
        .handle_incoming(&Processing::default(), banned)
        .await;

    let observed = message("2", "100", "일반 메시지", OBSERVER);
    let processing = Processing::default();
    Attribution::Message(processing.clone())
        .scope(fixture.service.observe_observer(&observed))
        .await;
    fixture.until(Fixture::idle).await;

    assert_eq!(locked(&fixture.generator.requests).len(), 0);
    assert_eq!(fixture.iris.sent().len(), 0);
    assert_eq!(processing.reported().as_str(), "success");
    fixture.close().await;
}
