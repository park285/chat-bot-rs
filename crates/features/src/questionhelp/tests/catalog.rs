use serde_json::{Value, json};

use crate::questionhelp::cards::Asset;
use crate::questionhelp::{Error, Help};

const ASSET: &[u8] = b"x";
const ASSET_SHA256: &str = "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881";

fn valid() -> Value {
    json!({
        "schema_version": 1,
        "heading": "H",
        "text_command_label": "L",
        "text_command": "!c",
        "cards": [{
            "id": "a",
            "title": "T",
            "asset": "a.png",
            "sha256": ASSET_SHA256,
            "entries": [{"syntax": "!a", "description": "d"}, {"syntax": "!b", "description": "e"}]
        }],
        "notes": ["n"],
        "examples": ["x", "y"]
    })
}

fn assemble(catalog: &Value, assets: &[Asset]) -> Result<Help, Error> {
    Help::assemble(&catalog.to_string(), assets)
}

fn problem(catalog: &Value, assets: &[Asset]) -> String {
    match assemble(catalog, assets) {
        Ok(_) => panic!("accepted {catalog}"),
        Err(error) => error.to_string(),
    }
}

fn edited(edit: impl FnOnce(&mut Value)) -> Value {
    let mut catalog = valid();
    edit(&mut catalog);
    catalog
}

#[test]
fn plaintext_lays_out_cards_then_notes_then_examples() {
    let help = assemble(&valid(), &[("a.png", ASSET)]).expect("valid catalog");
    assert_eq!(
        help.plaintext(),
        "H\n\nL\n!c\n\nT\n!a\n  d\n!b\n  e\n\n안내\n- n\n\n예시\n- x\n- y"
    );
    let bare = edited(|catalog| {
        catalog["notes"] = json!([]);
        catalog.as_object_mut().expect("object").remove("examples");
    });
    let help = assemble(&bare, &[("a.png", ASSET)]).expect("valid catalog");
    assert_eq!(help.plaintext(), "H\n\nL\n!c\n\nT\n!a\n  d\n!b\n  e");
}

#[test]
fn invalid_catalogs_are_rejected_with_the_failing_rule() {
    let assets = [("a.png", ASSET)];
    let cases: Vec<(Value, &str)> = vec![
        (
            edited(|c| c["schema_version"] = json!(2)),
            "schema_version = 2, want 1",
        ),
        (
            edited(|c| c["heading"] = json!(" ")),
            "text metadata must not be blank",
        ),
        (edited(|c| c["cards"] = json!([])), "must include cards"),
        (
            edited(|c| c["cards"][0]["sha256"] = json!("")),
            "card 0 metadata must not be blank",
        ),
        (
            edited(|c| c["cards"][0]["entries"] = json!([])),
            "card \"a\" must include entries",
        ),
        (
            edited(|c| c["cards"][0]["entries"][1]["description"] = json!("\t")),
            "card \"a\" entry 1 must not be blank",
        ),
        (
            edited(|c| c["notes"] = json!(["ok", ""])),
            "notes: question help catalog note 1 must not be blank",
        ),
        (
            edited(|c| c["examples"] = json!([" "])),
            "examples: question help catalog example 0 must not be blank",
        ),
    ];
    for (catalog, want) in cases {
        let got = problem(&catalog, &assets);
        assert!(got.contains(want), "{got:?} lacks {want:?}");
    }
}

#[test]
fn duplicate_cards_assets_and_member_names_are_rejected() {
    let card = valid()["cards"][0].clone();
    let mut second = card.clone();
    second["asset"] = json!("b.png");
    let ids = edited(|c| c["cards"] = json!([card.clone(), second]));
    assert!(
        problem(&ids, &[("a.png", ASSET), ("b.png", ASSET)])
            .contains("card id \"a\" is duplicated")
    );
    let mut renamed = card.clone();
    renamed["id"] = json!("b");
    let assets = edited(|c| c["cards"] = json!([card, renamed]));
    assert!(problem(&assets, &[("a.png", ASSET)]).contains("asset \"a.png\" is duplicated"));
    let doubled = valid().to_string().replacen(
        "\"heading\":\"H\"",
        "\"heading\":\"H\",\"heading\":\"G\"",
        1,
    );
    assert!(matches!(
        Help::assemble(&doubled, &[("a.png", ASSET)]),
        Err(Error::Parse(_))
    ));
}

#[test]
fn cards_must_match_the_embedded_assets_exactly() {
    assert!(problem(&valid(), &[("b.png", ASSET)]).contains("references unknown asset \"a.png\""));
    assert!(problem(&valid(), &[("a.png", b"y")]).contains("SHA-256 = "));
    assert!(
        problem(&valid(), &[("a.png", ASSET), ("b.png", ASSET)])
            .contains("cards = 1, embedded assets = 2")
    );
}
