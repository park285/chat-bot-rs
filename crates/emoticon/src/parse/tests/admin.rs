use std::collections::BTreeMap;

use crate::parse::{AdminAction, AdminCommand, Command};

fn admin(raw: &str) -> AdminCommand<'_> {
    match Command::parse(raw) {
        Some(Command::Admin(command)) => command,
        other => panic!("{raw:?} parsed as {other:?}"),
    }
}

#[test]
fn bare_admin_shows_usage() {
    let command = admin("!관리자");
    assert_eq!(command.action, AdminAction::Usage);
    assert_eq!(command.options, BTreeMap::new());
    assert_eq!(command.positionals, Vec::<&str>::new());
}

#[test]
fn admin_actions_map_korean_words() {
    for (raw, action) in [
        ("!관리자 상태", AdminAction::Status),
        ("!관리자 감사", AdminAction::Audit),
        ("!관리자 세션", AdminAction::Session),
        ("!관리자 세션리셋", AdminAction::SessionReset),
        ("!관리자\u{3000}세션초기화 ", AdminAction::SessionReset),
        ("!관리자 status", AdminAction::Usage),
    ] {
        assert_eq!(admin(raw).action, action, "{raw:?}");
    }
    let names: Vec<&str> = [
        AdminAction::Usage,
        AdminAction::Status,
        AdminAction::Audit,
        AdminAction::Session,
        AdminAction::SessionReset,
    ]
    .map(|value| value.into_str())
    .to_vec();
    assert_eq!(
        names,
        ["usage", "status", "audit", "session", "session_reset"]
    );
}

#[test]
fn admin_session_reset_reads_key_value_options() {
    let command = admin("!관리자 세션리셋 roomId=room-1 userId=user-1");
    assert_eq!(command.action, AdminAction::SessionReset);
    assert_eq!(
        command.options,
        BTreeMap::from([("roomId", "room-1"), ("userId", "user-1")])
    );
    assert_eq!(command.positionals, Vec::<&str>::new());
}

#[test]
fn admin_arguments_without_a_key_or_value_stay_positional() {
    let command = admin("!관리자 감사 a=b=c =x y= = limit=10 limit=20 plain");
    assert_eq!(
        command.options,
        BTreeMap::from([("a", "b=c"), ("limit", "20")])
    );
    assert_eq!(command.positionals, ["=x", "y=", "=", "plain"]);
}

#[test]
fn unknown_admin_action_keeps_its_arguments() {
    let command = admin("!관리자 foo x=1 y");
    assert_eq!(command.action, AdminAction::Usage);
    assert_eq!(command.options, BTreeMap::from([("x", "1")]));
    assert_eq!(command.positionals, ["y"]);
}
