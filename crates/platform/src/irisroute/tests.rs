use super::Role;

#[test]
fn classify_accepts_only_the_chatbot_routes() {
    let cases = [
        ("", Some(Role::Primary)),
        (" chatbotrs ", Some(Role::Primary)),
        ("\u{3000}chatbotrs\t", Some(Role::Primary)),
        ("chatbotrs-observer", Some(Role::Observer)),
        ("hololive", None),
        ("CHATBOTRS", None),
        ("\u{200b}chatbotrs", None),
    ];
    for (route, want) in cases {
        assert_eq!(Role::classify(route), want, "{route:?}");
    }
}
