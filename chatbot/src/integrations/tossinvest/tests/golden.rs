use super::responder::{CLIENT_ID, CLIENT_KEY, Reply, Responder};
use crate::integrations::tossinvest::{ListFilter, Market};
use crate::platform::useragent::KAKAOTALK_ANDROID;

#[tokio::test]
async fn tossinvest_client_enforces_token_and_api_header_contracts() {
    let token_reply = Reply::json(
        200,
        r#"{"access_token":"tok-1","token_type":"Bearer","expires_in":3600}"#,
    );
    let stocks_reply = Reply::json(
        200,
        r#"{"result":[{"symbol":"005930","name":"삼성전자","securityType":"STOCK","isCommonShare":true,"isinCode":"KR7005930003"}]}"#,
    );
    let responder = Responder::start(vec![token_reply], vec![stocks_reply]).await;
    let client = responder.client();
    let stocks = client
        .list_stocks(Market::Kospi, ListFilter::default())
        .await
        .expect("list stocks");
    assert_eq!(stocks.len(), 1);
    assert_eq!(stocks[0].symbol, "005930");
    assert_eq!(stocks[0].name, "삼성전자");

    let requests = responder.requests();
    assert_eq!(requests.len(), 2);
    let token_req = requests
        .iter()
        .find(|r| r.is_token())
        .expect("token request");
    assert_eq!(token_req.header("accept"), Some("application/json"));
    assert_eq!(token_req.header("accept-encoding"), Some("identity"));
    assert_eq!(token_req.header("user-agent"), Some(KAKAOTALK_ANDROID));
    assert_eq!(
        token_req.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(
        token_req.body,
        format!("client_id={CLIENT_ID}&client_secret={CLIENT_KEY}&grant_type=client_credentials")
    );

    let api_req = requests
        .iter()
        .find(|r| !r.is_token())
        .expect("api request");
    assert_eq!(api_req.header("authorization"), Some("Bearer tok-1"));
    assert_eq!(api_req.header("content-type"), None);
    assert_eq!(api_req.header("user-agent"), Some(KAKAOTALK_ANDROID));
}
