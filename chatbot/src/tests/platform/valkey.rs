use std::sync::Arc;
use std::time::Duration;

use chatbot_observability::health::Dependency;
use chatbot_observability::{Metrics, Moment};
use chatbot_platform::valkey::Settings;
use chatbot_state::testsupport::valkey as disposable;
use chatbot_valkey::{InfoSource, Retry, Target, connect, run_sampler};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn connects_pings_and_observes_a_real_valkey() {
    if disposable::connect().await.is_none() {
        return;
    }
    let address = std::env::var("TEST_VALKEY_ADDR").expect("owned Valkey address");
    let target = Target::parse(&Settings {
        url: &format!("redis://{}", address.trim()),
        ..Settings::default()
    })
    .expect("target");
    let valkey = connect(&target, Retry::default(), &CancellationToken::new())
        .await
        .expect("connect");
    Dependency::ping(&valkey).await.expect("ping");
    let info = valkey.info().await.expect("INFO");
    let metrics = Arc::new(Metrics::default());
    metrics
        .observe_valkey_info(&info, valkey.endpoint(), Moment::now())
        .expect("real INFO reply parses");
    metrics.observe_valkey_unavailable();
    let cancel = CancellationToken::new();
    let sampler = tokio::spawn({
        let (valkey, metrics, cancel) = (valkey.clone(), Arc::clone(&metrics), cancel.clone());
        async move { run_sampler(&valkey, &metrics, &cancel).await }
    });
    let scrape = || {
        let scrape = chatbot_observability::Scrape {
            signatures: iris_client::webhook::SignatureVersionDiagnostics::default(),
            inbox: None,
            workers: None,
            at: Moment::now(),
        };
        String::from_utf8(metrics.render(&scrape)).expect("UTF-8")
    };
    let mut observed = false;
    for _ in 0..50 {
        if scrape().contains("\nchat_bot_valkey_observation_success 1\n") {
            observed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    cancel.cancel();
    sampler.await.expect("sampler joins");
    assert!(observed, "{}", scrape());
    let endpoint = format!(
        r#"chat_bot_valkey_node_info{{valkey_endpoint="{}"}}"#,
        target.endpoint()
    );
    assert!(!scrape().contains(&endpoint));
}
