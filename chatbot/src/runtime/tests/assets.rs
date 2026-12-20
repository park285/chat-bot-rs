use super::super::Assets;
use super::support::Fixture;

#[tokio::test]
async fn repository_assets_satisfy_every_required_key() {
    let fixture = Fixture::new();
    let config = fixture.load().expect("config");
    fixture.init_messages().await;
    let assets = Assets::load(&config).await.expect("load repository assets");
    assert!(std::sync::Arc::strong_count(&assets.messages) >= 1);
}

#[tokio::test]
async fn missing_message_keys_are_named() {
    let fixture = Fixture::new();
    let mut config = fixture.load().expect("config");
    let messages = fixture.file("messages.yml", "bot:\n  usage: \"사용법\"\n");
    config.assets.messages = messages.into();
    let Err(error) = chatbot_session::messages::install(
        &config.state_db_path.with_file_name("templates.db"),
        &config.assets.messages,
    )
    .await
    else {
        panic!("incomplete catalog accepted");
    };
    let rendered = chatbot_platform::errorchain::Chain(&error).to_string();
    assert!(rendered.contains("bot.status.dashboard"), "{rendered}");
}
