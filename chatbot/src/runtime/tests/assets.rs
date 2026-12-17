use super::super::Assets;
use super::support::Fixture;

#[test]
fn repository_assets_satisfy_every_required_key() {
    let config = Fixture::new().load().expect("config");
    let assets = Assets::load(&config.assets).expect("load repository assets");
    assert!(std::sync::Arc::strong_count(&assets.messages) >= 1);
}

#[test]
fn missing_message_keys_are_named() {
    let fixture = Fixture::new();
    let mut config = fixture.load().expect("config");
    let messages = fixture.file("messages.yml", "bot:\n  usage: \"사용법\"\n");
    config.assets.messages = messages.into();
    let Err(error) = Assets::load(&config.assets) else {
        panic!("incomplete catalog accepted");
    };
    let rendered = chatbot_platform::errorchain::Chain(&error).to_string();
    assert!(rendered.contains("bot.status.dashboard"), "{rendered}");
}
