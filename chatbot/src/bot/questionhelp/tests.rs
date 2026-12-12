mod catalog;
mod limiter;

use super::Help;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn help() -> Help {
    Help::embedded().expect("embedded help is approved")
}

#[test]
fn cards_match_the_approved_static_assets() {
    let help = help();
    let approved: Vec<_> = help
        .cards()
        .iter()
        .map(|card| (card.id.as_str(), card.asset.as_str(), card.sha256.as_str()))
        .collect();
    assert_eq!(
        approved,
        [
            (
                "basic",
                "commands-basic.png",
                "921d26c9a6180ca055eafdf6198c066266fb54be897b3a8fb281323ed0109988"
            ),
            (
                "session-user",
                "commands-session-user.png",
                "3feda4cbb0d80a694454a0f5ee352e5c7dddf38ed3a8af9ac23bfeb0374e6412"
            ),
            (
                "image-tools",
                "commands-image-tools.png",
                "9cefc8a03e1560ee27f0c4ca765ceb1d1438c2bedd485d77232a096344e6311c"
            ),
        ]
    );
    for card in help.cards() {
        assert!(card.data.starts_with(PNG_SIGNATURE), "{}", card.id);
    }
}

#[test]
fn plaintext_covers_the_whole_catalog() {
    let help = help();
    let (text, catalog) = (help.plaintext(), help.catalog());
    for want in [
        "!질문 페르소나 <이름>",
        "대화 페르소나 조회 · 변경",
        catalog.text_command.as_str(),
    ] {
        assert!(text.contains(want), "missing {want:?}");
    }
    let lines = catalog.cards.iter().flat_map(|card| {
        std::iter::once(&card.title).chain(
            card.entries
                .iter()
                .flat_map(|entry| [&entry.syntax, &entry.description]),
        )
    });
    for line in lines.chain(&catalog.notes).chain(&catalog.examples) {
        assert!(text.contains(line.as_str()), "missing {line:?}");
    }
}
