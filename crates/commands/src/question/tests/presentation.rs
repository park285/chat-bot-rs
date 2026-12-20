use std::time::{Duration, Instant};

use chatbot_session::messages::Catalog;

use crate::question::{
    Dashboard, Layout, STATUS_UNAVAILABLE, StatusSnapshot, on_off, sanitized_status_name,
};

const PIPE: &str = "bot:\n  status:\n    dashboard: \"{Name}|{Thread}|{Image}|{Usage}|{Help}\"\n    dashboard_with_help: \"H:{Name}|{Thread}|{Image}|{Usage}|{Help}\"\n";
const COMPACT_ONLY: &str = "bot:\n  status:\n    dashboard: \"{Name}/{Usage}/{Thread}\"\n";
const BIDI: [char; 12] = [
    '\u{61C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}',
    '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
];

fn catalog(yaml: &str) -> Catalog {
    Catalog::from_yaml(yaml).expect("parse test catalog")
}

fn status() -> StatusSnapshot {
    StatusSnapshot {
        thread: "ON".to_owned(),
        image: "3/10".to_owned(),
        usage: "2500 토큰".to_owned(),
    }
}

#[test]
fn on_off_labels_thread_preference() {
    assert_eq!((on_off(true), on_off(false)), ("ON", "OFF"));
}

#[test]
fn unknown_status_defaults_to_unavailable() {
    let snapshot = StatusSnapshot::default();
    assert_eq!(
        [snapshot.thread, snapshot.image, snapshot.usage],
        [STATUS_UNAVAILABLE; 3].map(str::to_owned)
    );
}

#[test]
fn dashboard_uses_the_help_template_only_when_asked_and_present() {
    let pipe = catalog(PIPE);
    let dashboard = Dashboard::new(&pipe, "HELP");
    assert_eq!(
        dashboard.render("홍길동", Layout::WithHelp, &status()),
        "H:홍길동|ON|3/10|2500 토큰|HELP"
    );
    assert_eq!(
        dashboard.render("홍길동", Layout::Compact, &status()),
        "홍길동|ON|3/10|2500 토큰|HELP"
    );
    let compact = catalog(COMPACT_ONLY);
    assert_eq!(
        Dashboard::new(&compact, "HELP").render("", Layout::WithHelp, &status()),
        "사용자/2500 토큰/ON"
    );
    let empty = catalog("bot:\n  other: x\n");
    assert_eq!(
        Dashboard::new(&empty, "HELP").render("홍길동", Layout::WithHelp, &status()),
        "HELP"
    );
}

#[test]
fn placeholders_inside_values_stay_literal() {
    let pipe = catalog(PIPE);
    let snapshot = StatusSnapshot {
        thread: "{Name}".to_owned(),
        ..status()
    };
    assert_eq!(
        Dashboard::new(&pipe, "{Usage}").render("{Help}{Thread}", Layout::Compact, &snapshot),
        "{Help}{Thread}|{Name}|3/10|2500 토큰|{Usage}"
    );
}

#[test]
fn status_name_sanitizes_controls_bidi_and_length() {
    for (raw, want) in [
        ("\n테\t스트\u{0}", "테스트"),
        ("", "사용자"),
        ("\u{202E}\u{202D}", "사용자"),
        ("\u{1} bob \u{1}", "bob"),
        ("\u{85}abc\u{85}", "abc"),
        ("a\u{0}b\u{0}c", "abc"),
    ] {
        assert_eq!(sanitized_status_name(raw), want, "{raw:?}");
    }
    let long = format!("{} x", "가".repeat(39));
    assert_eq!(sanitized_status_name(&long), "가".repeat(39));
    assert_eq!(sanitized_status_name(&"a".repeat(41)), "a".repeat(40));
}

#[test]
fn status_name_scans_a_bounded_prefix() {
    let hidden = format!("{}late", " ".repeat(4100));
    assert_eq!(sanitized_status_name(&hidden), "사용자");
    let huge = "\u{1}".repeat(8 << 20);
    let started = Instant::now();
    assert_eq!(sanitized_status_name(&huge), "사용자");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

struct Letters(u64);

impl Letters {
    fn next(&mut self) -> char {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let pick = (self.0 >> 33) % 8;
        let raw = match pick {
            0 => 0x20 + (self.0 >> 40) % 0x60,
            1 => (self.0 >> 40) % 0x20,
            2 => 0x80 + (self.0 >> 40) % 0x40,
            3 => 0xAC00 + (self.0 >> 40) % 11_172,
            4 => 0x2000 + (self.0 >> 40) % 0x70,
            5 => 0x1F300 + (self.0 >> 40) % 0x300,
            _ => (self.0 >> 40) % 0x11_0000,
        };
        char::from_u32(u32::try_from(raw).unwrap_or(0x20)).unwrap_or('\u{FFFD}')
    }
}

#[test]
fn status_name_invariants_hold_for_generated_names() {
    let mut letters = Letters(0x5EED);
    for round in 0..20_000_u64 {
        let length = usize::try_from(round % 64).unwrap_or(0);
        let raw: String = (0..length).map(|_| letters.next()).collect();
        let name = sanitized_status_name(&raw);
        assert_ne!(name, "");
        assert!(name.chars().count() <= 40, "{raw:?}");
        assert!(
            !name
                .chars()
                .any(|letter| letter.is_control() || BIDI.contains(&letter)),
            "{raw:?}"
        );
        assert_eq!(name.trim(), name, "{raw:?}");
    }
}
