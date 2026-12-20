use std::fs;
use std::path::Path;

use crate::prompt::{PromptError, Store, TemplateError};

fn store(yaml: &str) -> Store {
    Store::from_yaml(yaml).expect("prompt yaml")
}

fn template_error(key: &str, source: TemplateError) -> PromptError {
    PromptError::Template {
        key: key.to_owned(),
        source,
    }
}

#[test]
fn renders_template_values() {
    let store = store("bot:\n  system: \"static\"\n  item: \"Hello {name}\"\n");
    assert_eq!(
        store.render("bot.item", &[("name", "Alice")]).as_deref(),
        Ok("Hello Alice")
    );
}

#[test]
fn loads_static_instructions() {
    let store = store("bot:\n  system: \"safe static\"\n  braces: \"plain {{ok}}\"\n");
    assert_eq!(
        store.require_instructions(&["bot.system", "bot.braces"]),
        Ok(())
    );
    assert_eq!(
        store.instruction("bot.system").as_deref(),
        Ok("safe static")
    );
    assert_eq!(store.instruction("bot.braces").as_deref(), Ok("plain {ok}"));
}

#[test]
fn requires_exact_template_variables() {
    let store = store("image_generation:\n  edit: \"Previous: {previous} Latest: {latest}\"\n");
    assert_eq!(
        store.require_variables("image_generation.edit", &["previous", "latest"]),
        Ok(())
    );
    assert_eq!(
        store.require_variables("image_generation.edit", &["previous"]),
        Err(PromptError::Variables {
            key: "image_generation.edit".to_owned(),
            actual: vec!["latest".to_owned(), "previous".to_owned()],
            expected: vec!["previous".to_owned()],
        })
    );
}

#[test]
fn loads_from_path_and_requires_keys() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("prompts.yml");
    fs::write(
        &path,
        "bot:\n  system: \"safe static\"\n  usage: \"Hello {name}\"\n",
    )
    .expect("write prompts");
    let store = Store::from_path(&path).expect("prompt store");
    assert_eq!(
        store
            .template("bot.usage")
            .map(|template| template.variables()),
        Ok(vec!["name"])
    );
    assert_eq!(store.require(&["bot.usage", "bot.system"]), Ok(()));
    assert_eq!(
        store.require(&["bot.usage", "bot.missing"]),
        Err(PromptError::MissingKey("bot.missing".to_owned()))
    );
}

#[test]
fn reports_the_failing_key_and_cause() {
    let store =
        store("bot:\n  system: \"unsafe {name}\"\n  usage: \"Hello {name}\"\n  broken: \"x }\"\n");
    assert_eq!(
        store.render("bot.missing", &[("name", "Alice")]),
        Err(PromptError::MissingKey("bot.missing".to_owned()))
    );
    assert_eq!(
        store.render("bot.usage", &[]),
        Err(template_error(
            "bot.usage",
            TemplateError::MissingValue("name".to_owned())
        ))
    );
    assert_eq!(
        store.require_instructions(&["bot.system"]),
        Err(template_error(
            "bot.system",
            TemplateError::Placeholder("name".to_owned())
        ))
    );
    assert_eq!(
        store.require(&["bot.broken"]),
        Err(template_error(
            "bot.broken",
            TemplateError::UnexpectedClose { at: 2 }
        ))
    );
}

#[test]
fn lists_sorted_child_keys_of_maps_only() {
    let store = store("persona:\n  miku:\n    anchor: \"a\"\n  default:\n    anchor: \"b\"\n");
    assert_eq!(store.child_keys("persona"), Ok(vec!["default", "miku"]));
    for key in ["persona.miku.anchor", "persona.none"] {
        assert_eq!(
            store.child_keys(key),
            Err(PromptError::MissingMap(key.to_owned()))
        );
    }
}

#[test]
fn repository_prompts_satisfy_their_callers() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/prompts.ko.yml");
    let store = Store::from_path(&path).expect("repository prompts");
    let instructions = [
        "bot.system",
        "bot.structured.system",
        "bot.structured.developer",
        "bot.final_output_rules",
        "bot.structured.developer_guidance.context",
        "bot.structured.developer_guidance.constraints",
        "chat_summary.system",
        "chat_summary.developer",
        "image_generation.system",
    ];
    assert_eq!(store.require_instructions(&instructions), Ok(()));
    for (key, names) in [
        (
            "image_generation.edit_refresh_user",
            &["previous", "latest"][..],
        ),
        (
            "chat_summary.user",
            &["roomId", "threadId", "messageCount", "messages_json"][..],
        ),
        ("bot.structured.time_context", &["currentTime"][..]),
    ] {
        assert_eq!(store.require_variables(key, names), Ok(()), "{key}");
    }
}
