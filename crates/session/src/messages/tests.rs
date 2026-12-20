use chatbot_platform::errorchain::Chain;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use super::{Catalog, LoadError, fill};

const DOCUMENT: &str = r#"w:
  literal: |
    a
    b
  stripped: |-
    a
  folded: >
    a
    b
  escaped: "tab\there \u263A"
  single: 'it''s'
  'quoted key': v
  anchored: &anchor shared
  alias: *anchor
---
ignored: second document
"#;

fn catalog(yaml: &str) -> Catalog {
    Catalog::from_yaml(yaml).unwrap()
}

#[test]
fn get_substitutes_each_parameter() {
    let catalog = catalog("bot:\n  usage: \"Use {command} here {n} {command}\"\n");
    let got = catalog.get("bot.usage", &[("command", &"!ask"), ("n", &3)]);
    assert_eq!(got, "Use !ask here 3 !ask");
    let chained = catalog.get("bot.usage", &[("command", &"{n}"), ("n", &-1)]);
    assert_eq!(chained, "Use {n} here -1 {n}");
    assert_eq!(
        catalog.get("bot.missing", &[("command", &"x")]),
        "bot.missing"
    );
    assert_eq!(catalog.get("bot", &[]), "bot");
}

#[test]
fn require_reports_the_first_missing_key() {
    let catalog = catalog("bot:\n  usage: ok\n  nested:\n    key: v\n");
    assert_eq!(catalog.require(&["bot.usage", "bot.nested.key"]), Ok(()));
    let error = catalog
        .require(&["bot.usage", "bot.nested", "bot.missing"])
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "missing message template key \"bot.nested\""
    );
    assert_eq!(Catalog::default().require(&[]), Ok(()));
}

#[test]
fn child_keys_are_sorted_and_only_for_tables() {
    let catalog = catalog("persona:\n  sosuke:\n    anchor: sosuke\n  miku:\n    anchor: miku\n");
    assert_eq!(catalog.child_keys("persona"), Some(vec!["miku", "sosuke"]));
    assert_eq!(catalog.child_keys("persona.sosuke.anchor"), None);
    assert_eq!(catalog.child_keys(" "), None);
    assert_eq!(catalog.lookup("persona.miku.anchor"), Some("miku"));
    assert_eq!(catalog.lookup("persona.miku"), None);
    assert_eq!(catalog.lookup(""), None);
}

#[test]
fn loads_catalogs_from_trimmed_paths() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("messages.yml");
    fs::write(&path, "bot:\n  usage: \"ok\"\n").unwrap();
    let catalog = Catalog::from_path(&format!("  {}  ", path.display())).unwrap();
    assert_eq!(catalog.lookup("bot.usage"), Some("ok"));
    assert_eq!(catalog.get("bot.missing", &[]), "bot.missing");
}

#[test]
fn yaml_errors_name_the_cleaned_path() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().display().to_string();
    fs::write(directory.path().join("broken.yml"), "bot: [").unwrap();
    let error = Catalog::from_path(&format!("{root}/./sub/../broken.yml")).unwrap_err();
    let prefix = format!(
        "load message templates from path {:?}: unmarshal yaml failed: ",
        format!("{root}/broken.yml")
    );
    assert!(Chain(&error).to_string().starts_with(&prefix), "{error}");
}

#[test]
fn path_must_name_a_regular_file() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().display().to_string();
    assert!(matches!(
        Catalog::from_path(" . "),
        Err(LoadError::MissingPath)
    ));
    assert!(matches!(
        Catalog::from_path(""),
        Err(LoadError::MissingPath)
    ));
    let directory_error = Catalog::from_path(&root).unwrap_err();
    let want = format!("message template path {root:?} is not a regular file");
    assert_eq!(directory_error.to_string(), want);
    let absent = Catalog::from_path(&format!("{root}/absent.yml"));
    assert!(matches!(absent, Err(LoadError::Stat(_))));
}

#[test]
fn runtime_catalogs_load() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../configs/");
    let cases = [
        ("messages.ko.yml", "bot.status.dashboard"),
        ("prompts.ko.yml", "image_generation.system"),
        ("personas.yml", "persona.default.anchor"),
    ];
    for (name, key) in cases {
        let catalog = Catalog::from_path(&format!("{root}{name}")).unwrap();
        assert!(
            catalog.lookup(key).is_some_and(|text| !text.is_empty()),
            "{name} {key}"
        );
    }
}

#[test]
fn block_scalars_quotes_anchors_and_first_document_load() {
    let keys = [
        "w.literal",
        "w.stripped",
        "w.folded",
        "w.escaped",
        "w.single",
        "w.quoted key",
        "w.alias",
        "ignored",
    ];
    let want = [
        Some("a\nb\n"),
        Some("a"),
        Some("a b\n"),
        Some("tab\there \u{263a}"),
        Some("it's"),
        Some("v"),
        Some("shared"),
        None,
    ];
    for yaml in [
        DOCUMENT.to_owned(),
        format!("\u{feff}{}", DOCUMENT.replace('\n', "\r\n")),
    ] {
        let catalog = catalog(&yaml);
        assert_eq!(keys.map(|key| catalog.lookup(key)), want);
    }
}

#[test]
fn plain_and_tagged_strings_keep_their_text() {
    let catalog = catalog(concat!(
        "w:\n  quoted: \"1\"\n  tagged: !!str 017\n  word: yes\n",
        "  date: 2024-01-02\n  underscored: 1_000\n  quoted_merge: \"<<\"\n",
    ));
    let got = [
        "quoted",
        "tagged",
        "word",
        "date",
        "underscored",
        "quoted_merge",
    ]
    .map(|key| catalog.lookup(&format!("w.{key}")));
    assert_eq!(
        got,
        [
            Some("1"),
            Some("017"),
            Some("yes"),
            Some("2024-01-02"),
            Some("1_000"),
            Some("<<"),
        ]
    );
}

#[test]
fn values_that_are_not_text_fail_with_their_location() {
    for (yaml, want) in [
        ("w:\n  b: True\n", "w.b: invalid type: boolean `true`"),
        ("w:\n  f: .5\n", "w.f: invalid type: floating point `0.5`"),
        ("w:\n  n: 7\n", "w.n: invalid type: integer `7`"),
        ("w:\n  z: ~\n", "w.z: invalid type: unit value"),
        ("w:\n  e:\n", "w.e: invalid type: unit value"),
        ("w:\n  l: [a]\n", "w.l: invalid type: sequence"),
        ("w:\n  t: !foo x\n", "w.t: invalid type: enum"),
        ("42", "invalid type: integer `42`"),
        ("- a\n", "invalid type: sequence"),
    ] {
        let error = Chain(&Catalog::from_yaml(yaml).unwrap_err()).to_string();
        assert!(
            error.starts_with(&format!("unmarshal yaml failed: {want}")),
            "{yaml:?}: {error}"
        );
    }
}

#[test]
fn merge_keys_duplicate_keys_and_non_text_keys_fail() {
    for (yaml, want) in [
        (
            "m:\n  <<: {x: a}\n",
            "m: merge keys are not supported in message templates",
        ),
        ("a: x\na: y\n", "duplicate message template key \"a\""),
        ("\"a\": x\na: y\n", "duplicate message template key \"a\""),
        ("1: x\n", "invalid type: integer `1`"),
        ("true: x\n", "invalid type: boolean `true`"),
    ] {
        let error = Chain(&Catalog::from_yaml(yaml).unwrap_err()).to_string();
        assert!(
            error.starts_with(&format!("unmarshal yaml failed: {want}")),
            "{yaml:?}: {error}"
        );
    }
    assert!(Catalog::from_yaml("bot: [").is_err());
}

#[test]
fn root_must_be_a_mapping() {
    for yaml in ["just text", "<<\n"] {
        let error = Catalog::from_yaml(yaml).unwrap_err();
        assert_eq!(error.to_string(), "unexpected yaml root type: string");
    }
    for yaml in ["", "~", "# comment\n"] {
        assert_eq!(catalog(yaml), Catalog::default(), "{yaml:?}");
    }
}

#[test]
fn substituted_values_stay_literal() {
    let catalog = catalog("greet: \"{Name} asked {Topic} {{Name}} {Missing}\"\n");
    let text = catalog.get("greet", &[("Name", &"{Topic}"), ("Topic", &"{Name}")]);
    assert_eq!(text, "{Topic} asked {Name} {{Topic}} {Missing}");
}

#[test]
fn fill_keeps_unknown_and_unclosed_placeholders() {
    let values: [super::Param<'_>; 2] = [("Name", &"bob"), ("Usage", &"1")];
    for (template, want) in [
        ("{Name}", "bob"),
        ("{{Name}}", "{bob}"),
        ("{a{Name}", "{abob"),
        ("{Name", "{Name"),
        ("{Unknown}{Usage}", "{Unknown}1"),
        ("}{Name}{", "}bob{"),
        ("", ""),
    ] {
        assert_eq!(fill(template, &values), want, "{template}");
    }
}

#[test]
fn fill_stays_linear_on_unclosed_braces() {
    let template = format!("{}}}", "{a".repeat(200_000));
    let started = Instant::now();
    let filled = fill(&template, &[("a", &"x")]);
    assert_eq!(filled, format!("{}x", "{a".repeat(199_999)));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn all_bot_messages_survive_sqlite_and_interpolate_only_once() {
    use super::specs::{OPTIONAL, REQUIRED};
    let text = include_str!("../../../../configs/messages.ko.yml");
    let dir = tempfile::tempdir().unwrap();
    let yaml = dir.path().join("messages.yml");
    let db = dir.path().join("state/templates.db");
    fs::write(&yaml, text).unwrap();
    super::install(&db, &yaml).await.unwrap();
    let published = Catalog::open(&db).await.unwrap();
    let imported = catalog(text);
    let declarations = REQUIRED.iter().chain(OPTIONAL);
    for &(name, vars) in declarations {
        let values: Vec<_> = vars
            .iter()
            .map(|arg| format!("값-{arg}-{{Name}}"))
            .collect();
        let args: Vec<super::Param<'_>> = vars
            .iter()
            .zip(&values)
            .map(|(&arg, value)| (arg, value as &dyn std::fmt::Display))
            .collect();
        assert_eq!(published.lookup(name), imported.lookup(name), "{name}");
        assert_eq!(
            published.get_in("81", name, &args),
            imported.get(name, &args),
            "{name}"
        );
    }
    let error = published.get("bot.errors.template_failed", &[]);
    assert_eq!(published.get("bot.session.pin_done", &[]), error);
    assert_eq!(
        published.get("bot.session.pin_done", &[("Seq", &"x".repeat(65537))]),
        error
    );
}

#[tokio::test]
async fn absent_optional_templates_keep_their_existing_behavior_after_import() {
    let source = include_str!("../../../../configs/messages.ko.yml");
    let dir = tempfile::tempdir().unwrap();
    let yaml = dir.path().join("older.yml");
    let db = dir.path().join("state/templates.db");
    let begin = source.find("    dashboard_with_help:").unwrap();
    let end = source.find("  thread:").unwrap();
    let mut older = source.to_owned();
    older.replace_range(begin..end, "");
    let usage = older.find("  profile:\n    usage:").unwrap() + "  profile:\n".len();
    let next = usage + older[usage..].find("    unavailable:").unwrap();
    older.replace_range(usage..next, "");
    let pending = older
        .lines()
        .find(|s| s.contains("delivery_pending:"))
        .unwrap();
    let blank = older.replace(pending, "    delivery_pending: '  '");
    fs::write(&yaml, blank).unwrap();
    super::install(&db, &yaml).await.unwrap();
    let loaded = Catalog::open(&db).await.unwrap();
    for key in [
        "bot.chat_summary.delivery_pending",
        "bot.status.dashboard_with_help",
    ] {
        assert!(loaded.lookup(key).is_none());
        assert!(loaded.get_if_present("81", key, &[]).is_none());
    }
    assert!(loaded.lookup("bot.status.dashboard").is_some());
    assert_eq!(
        loaded.get_in("81", "bot.profile.usage", &[]),
        catalog(source).get("bot.profile.usage", &[])
    );
}

#[tokio::test]
async fn template_installation_rejects_preexisting_sqlite_companions() {
    let dir = tempfile::tempdir().unwrap();
    let yaml = dir.path().join("source.yml");
    fs::write(&yaml, include_str!("../../../../configs/messages.ko.yml")).unwrap();
    for suffix in ["", "-wal", "-shm", "-journal", ".lock"] {
        let private = tempfile::tempdir().unwrap();
        let private = private.path();
        fs::set_permissions(private, fs::Permissions::from_mode(0o700)).unwrap();
        let occupied = private.join(format!("templates.db{suffix}"));
        let path = private.join("templates.db");
        assert!(super::database_path(&occupied).is_err());
        fs::write(&occupied, b"existing state").unwrap();
        assert!(super::install(&path, &yaml).await.is_err());
        assert_eq!(fs::read(&occupied).unwrap(), b"existing state");
        assert_eq!(path.exists(), suffix.is_empty());
        fs::remove_file(occupied).unwrap();
        super::install(&path, &yaml).await.unwrap();
    }
}
