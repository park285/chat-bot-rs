use chatbot_session::messages::Catalog;

use crate::question::{Dashboard, Layout, StatusSnapshot, sanitized_status_name};

const MESSAGES: &str = include_str!("../../../../../configs/messages.ko.yml");

#[test]
fn sanitized_status_name_strips_controls_before_trimming_and_caps_scan() {
    assert_eq!(sanitized_status_name("\u{0007}  민수  \u{0001}"), "민수");
    let padded = format!("{}민수", " ".repeat(4097));
    assert_eq!(sanitized_status_name(&padded), "사용자");
}

#[test]
fn dashboard_substitutes_placeholders_in_one_pass() {
    let catalog = Catalog::from_yaml(MESSAGES).expect("messages catalog");
    let dashboard = Dashboard::new(&catalog, "도움말");
    let rendered = dashboard.render(
        "{ThreadStatus}",
        Layout::Compact,
        &StatusSnapshot {
            thread: "ON".to_owned(),
            image: "OFF".to_owned(),
            usage: "1/10".to_owned(),
        },
    );
    assert!(rendered.contains("{ThreadStatus}"), "{rendered}");
    assert!(rendered.contains("ON"), "{rendered}");
}
