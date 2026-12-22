use std::collections::HashMap;

use super::{Index, search_key};
use crate::profile::roster::RoomNames;

const ROOM: &str = "18219201472247343";
const NAME: &str = "고정이";

type Rooms<'a> = &'a [(&'a str, &'a [(&'a str, &'a str)])];

fn rooms(entries: Rooms<'_>) -> HashMap<String, RoomNames> {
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

fn reverse_scan(users: &RoomNames, query: &str) -> Vec<String> {
    let target = search_key(query);
    if target.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<String> = users
        .iter()
        .filter(|(_, name)| search_key(name) == target)
        .map(|(user, _)| user.clone())
        .collect();
    found.sort_unstable();
    found
}

#[test]
fn index_matches_a_reverse_scan_of_the_room() {
    let scoped = rooms(&[
        (ROOM, &[("777", NAME), ("778", NAME), ("779", "다른고정닉")]),
        ("otherroom", &[("888", "남의방고정닉")]),
    ]);
    let index = Index::build(&scoped);
    assert_eq!((index.rooms(), index.names()), (2, 3));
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
    let index = Index::build(&rooms(&[(ROOM, &[("777", "수달 본캐")])]));
    assert_eq!(index.lookup(ROOM, "수달본캐"), ["777"]);
    assert_eq!(
        index.lookup(&format!(" {ROOM}\t"), " 수달\u{3000}본캐 "),
        ["777"]
    );
    assert_eq!(index.lookup(ROOM, " \t "), Vec::<String>::new());
}

#[test]
fn empty_input_builds_an_empty_index() {
    let index = Index::build(&rooms(&[]));
    assert!(index.is_empty());
    assert_eq!((index.rooms(), index.names()), (0, 0));
    assert_eq!(index.lookup(ROOM, NAME), Vec::<String>::new());
}

#[test]
fn blank_rooms_users_and_names_are_dropped() {
    let index = Index::build(&rooms(&[
        (" ", &[("777", NAME), ("778", NAME)]),
        (ROOM, &[(" ", NAME), ("779", "\t"), ("780", NAME)]),
    ]));
    assert_eq!((index.rooms(), index.names()), (1, 1));
    assert_eq!(index.lookup(" ", NAME), Vec::<String>::new());
    assert_eq!(index.lookup(ROOM, NAME), ["780"]);
}

#[test]
fn rooms_that_trim_to_the_same_id_share_one_sorted_entry() {
    let index = Index::build(&rooms(&[
        (ROOM, &[("b", NAME)]),
        (&format!(" {ROOM} "), &[("a", NAME), (" b", NAME)]),
    ]));
    assert_eq!((index.rooms(), index.names()), (1, 1));
    assert_eq!(index.lookup(ROOM, NAME), ["a", "b", "b"]);
}
