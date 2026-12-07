use std::collections::BTreeSet;
use std::time::{Duration, UNIX_EPOCH};

use super::super::id::session_id_at;
use super::super::{SessionId, SessionIdError};

#[test]
fn ids_encode_the_millisecond_clock_and_entropy_in_crockford_base32() {
    let at = UNIX_EPOCH + Duration::from_millis(1_469_918_176_385);
    let id = session_id_at(at, [0; 10]).expect("encode id");
    assert_eq!(id, "01ARYZ6S41".to_owned() + &"0".repeat(16));
    let maxed = session_id_at(at, [0xff; 10]).expect("encode id");
    assert_eq!(maxed, "01ARYZ6S41".to_owned() + &"Z".repeat(16));
}

#[test]
fn ids_outside_the_ulid_clock_range_are_rejected() {
    let late = UNIX_EPOCH + Duration::from_millis(1 << 48);
    assert_eq!(session_id_at(late, [0; 10]), Err(SessionIdError::Clock));
    let latest = UNIX_EPOCH + Duration::from_millis((1 << 48) - 1);
    assert_eq!(
        session_id_at(latest, [0xff; 10]),
        Ok("7".to_owned() + &"Z".repeat(25))
    );
}

#[test]
fn generated_ids_are_valid_and_unique() {
    let ids: BTreeSet<SessionId> = (0..2048)
        .map(|_| SessionId::generate().expect("generate id"))
        .collect();
    assert_eq!(ids.len(), 2048);
    assert!(
        ids.iter()
            .all(|id| id.as_str().len() == 26 && SessionId::is_valid(id.as_str()))
    );
}

#[test]
fn concurrent_generation_stays_unique() {
    let handles: [_; 8] = std::array::from_fn(|_| {
        std::thread::spawn(|| {
            (0..256)
                .map(|_| SessionId::generate().expect("generate id"))
                .collect::<Vec<_>>()
        })
    });
    let ids: BTreeSet<SessionId> = handles
        .into_iter()
        .flat_map(|handle| handle.join().expect("generator thread"))
        .collect();
    assert_eq!(ids.len(), 8 * 256);
}

#[test]
fn validation_follows_strict_ulid_parsing() {
    for valid in [
        "01JQZ0R8V5N2QX8T4WYK3ZB7HD",
        "01jqz0r8v5n2qx8t4wyk3zb7hd",
        "7ZZZZZZZZZZZZZZZZZZZZZZZZZ",
        "00000000000000000000000000",
    ] {
        assert!(SessionId::is_valid(valid), "{valid}");
        assert_eq!(
            SessionId::parse(valid).as_ref().map(SessionId::as_str),
            Some(valid)
        );
    }
    for invalid in [
        "",
        "01JQZ0R8V5N2QX8T4WYK3ZB7H",
        "01JQZ0R8V5N2QX8T4WYK3ZB7HDX",
        "8ZZZZZZZZZZZZZZZZZZZZZZZZZ",
        "01JQZ0R8V5N2QX8T4WYK3ZB7HI",
        "01JQZ0R8V5N2QX8T4WYK3ZB7HL",
        "01JQZ0R8V5N2QX8T4WYK3ZB7HO",
        "01JQZ0R8V5N2QX8T4WYK3ZB7Hu",
        " 1JQZ0R8V5N2QX8T4WYK3ZB7HD",
        "01JQZ0R8V5N2QX8T4WYK3ZB7é",
    ] {
        assert!(!SessionId::is_valid(invalid), "{invalid}");
        assert!(SessionId::parse(invalid).is_none(), "{invalid}");
    }
}
