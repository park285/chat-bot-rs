mod cursor;
mod events;
mod golden;
mod notices;
mod render;
mod stats;
mod summary;
mod summary_job;
pub(super) mod support;

use chatbot_features::types::MessageContext;

use super::Scope;

#[test]
fn scope_trims_identifiers_and_scopes_threads_only_when_threaded() {
    let scope = Scope::new(" 1 ", " 2 ", " ");
    assert_eq!(
        (scope.room_id(), scope.user_id(), scope.thread_id()),
        ("1", "2", "")
    );
    let meta = MessageContext {
        room_id: "1".to_owned(),
        user_id: "2".to_owned(),
        observed_thread_id: " 9 ".to_owned(),
        thread_scope: 1,
        ..MessageContext::default()
    };
    assert_eq!(Scope::from_meta(&meta).thread_id(), "");
    let threaded = MessageContext {
        thread_scope: 2,
        ..meta
    };
    assert_eq!(Scope::from_meta(&threaded).thread_id(), "9");
}
