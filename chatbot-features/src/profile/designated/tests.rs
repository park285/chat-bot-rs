use std::collections::BTreeMap;

use super::{Index, Stats, search_key};

const ROOM: &str = "18219201472247343";
const NAME: &str = "고정이";

type Scoped = BTreeMap<String, BTreeMap<String, String>>;
type Rooms<'a> = &'a [(&'a str, &'a [(&'a str, &'a str)])];

fn rooms(entries: Rooms<'_>) -> Scoped {
    entries
        .iter()
        .map(|(room, users)| {
            let users = users
                .iter()
                .map(|(user, name)| ((*user).to_owned(), (*name).to_owned()))
                .collect();
            ((*room).to_owned(), users)
        })
        .collect()
}

fn reverse_scan(users: &BTreeMap<String, String>, query: &str) -> Vec<String> {
    let target = search_key(query);
    if target.is_empty() {
        return Vec::new();
    }
    users
        .iter()
        .filter(|(_, name)| search_key(name) == target)
        .map(|(user, _)| user.clone())
        .collect()
}

#[test]
fn index_matches_a_reverse_scan_of_the_room() {
    let scoped = rooms(&[
        (ROOM, &[("777", NAME), ("778", NAME), ("779", "다른고정닉")]),
        ("otherroom", &[("888", "남의방고정닉")]),
    ]);
    let (index, stats) = Index::build(&scoped);
    assert_eq!(
        stats,
        Stats {
            rooms: 2,
            entries: 4,
            dropped: 0
        }
    );
    for query in [NAME, "다른고정닉", "남의방고정닉", "없는닉"] {
        assert_eq!(
            index.lookup(ROOM, query),
            reverse_scan(&scoped[ROOM], query),
            "{query}"
        );
    }
    assert_eq!(index.lookup(ROOM, "남의방고정닉"), Vec::<String>::new());
    assert_eq!(index.lookup(ROOM, NAME), ["777", "778"]);
}

#[test]
fn lookup_ignores_whitespace_in_names_queries_and_rooms() {
    let (index, _) = Index::build(&rooms(&[(ROOM, &[("777", "수달 본캐")])]));
    assert_eq!(index.lookup(ROOM, "수달본캐"), ["777"]);
    assert_eq!(
        index.lookup(&format!(" {ROOM}\t"), " 수달\u{3000}본캐 "),
        ["777"]
    );
    assert_eq!(index.lookup(ROOM, " \t "), Vec::<String>::new());
}

#[test]
fn empty_input_builds_an_empty_index() {
    let (index, stats) = Index::build(&rooms(&[]));
    assert!(index.is_empty());
    assert_eq!(stats, Stats::default());
    assert_eq!(index.lookup(ROOM, NAME), Vec::<String>::new());
}

#[test]
fn blank_rooms_users_and_names_are_dropped() {
    let (index, stats) = Index::build(&rooms(&[
        (" ", &[("777", NAME), ("778", NAME)]),
        (ROOM, &[(" ", NAME), ("779", "\t"), ("780", NAME)]),
    ]));
    assert_eq!(
        stats,
        Stats {
            rooms: 1,
            entries: 1,
            dropped: 4
        }
    );
    assert_eq!(index.lookup(ROOM, NAME), ["780"]);
}

#[test]
fn rooms_that_trim_to_the_same_id_share_one_sorted_entry() {
    let (index, stats) = Index::build(&rooms(&[
        (ROOM, &[("b", NAME)]),
        (&format!(" {ROOM} "), &[("a", NAME), (" b", NAME)]),
    ]));
    assert_eq!(
        stats,
        Stats {
            rooms: 1,
            entries: 3,
            dropped: 0
        }
    );
    assert_eq!(index.lookup(ROOM, NAME), ["a", "b", "b"]);
}
