use chatbot_platform::errorchain::Chain;

use std::path::Path;

use super::super::CommentPicker;

const TWO_RANGES: &str = "\ncommon:\n  - \"common1\"\nranges:\n  - max_temp: 10\n    comments:\n      - \"cold\"\n  - min_temp: 10\n    comments:\n      - \"warm\"\n";

fn picker(raw: &str) -> CommentPicker {
    CommentPicker::from_yaml(raw).unwrap_or_else(|error| panic!("{error}"))
}

fn pool(picker: &CommentPicker, temp: f64) -> Vec<&str> {
    let mut size = 0;
    picker.pick_with(temp, |len| {
        size = len;
        0
    });
    (0..size)
        .filter_map(|index| picker.pick_with(temp, |_| index))
        .collect()
}

#[test]
fn ranges_select_comments_before_common() {
    let picker = picker(TWO_RANGES);
    assert_eq!(
        [-5.0, 0.0, 10.0, 30.0, f64::NAN].map(|temp| pool(&picker, temp)),
        [
            vec!["cold", "common1"],
            vec!["cold", "common1"],
            vec!["warm", "common1"],
            vec!["warm", "common1"],
            vec!["cold", "common1"],
        ]
    );
}

#[test]
fn empty_and_null_entries_become_empty_values() {
    assert_eq!(
        picker("common:\n  - \"fallback\"").pick(15.0),
        Some("fallback")
    );
    assert_eq!(picker("{}").pick(15.0), None);
    assert_eq!(picker("").pick(15.0), None);
    let nulls = picker("common: [~, x]\nranges: [~, {min_temp: 0, comments: [y, ~]}]\n");
    assert_eq!(pool(&nulls, 3.0), ["y", "x"]);
    assert_eq!(pool(&nulls, -3.0), ["x"]);
    assert!(
        CommentPicker::from_yaml("{{invalid")
            .err()
            .map_or_default(|error| Chain(&error).to_string())
            .starts_with("unmarshal hangang comments: ")
    );
}

#[test]
fn repository_comments_cover_every_range() {
    let configs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs");
    let picker = CommentPicker::load(&configs.join("hangang_comments.ko.yml"))
        .unwrap_or_else(|error| panic!("{error}"));
    let firsts: Vec<&str> = [4.9, 5.0, 14.99, 15.0, 20.0, 25.0, 40.0]
        .map(|temp| pool(&picker, temp))
        .iter()
        .map(|pool| pool[0])
        .collect();
    assert_eq!(
        firsts,
        [
            "꽁꽁 얼어붙은 한강 위로 파산한 개미가 걸어다닙니다",
            "심장이 멈추기 딱 좋은 온도입니다",
            "입수 시 생존 가능성을 먼저 검색해보세요",
            "뛰어들면 후회, 안 뛰어들어도 후회",
            "인간이 들어가도 되는 온도입니다",
            "한강이 온수풀이 되었습니다",
            "한강이 온수풀이 되었습니다",
        ]
    );
    assert_eq!(pool(&picker, 4.9).len(), 11);
    assert!(
        CommentPicker::load(&configs.join("missing.yml"))
            .err()
            .map_or_default(|error| Chain(&error).to_string())
            .starts_with("read hangang comments file: ")
    );
}
