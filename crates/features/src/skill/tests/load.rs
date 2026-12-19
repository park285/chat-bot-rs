use chatbot_platform::errorchain::Chain;

use std::fs;
use std::os::unix::fs::symlink;

use super::super::{FILE_NAME, Registry};
use super::{load, load_error, skill_markdown, temp_dir, write_file, write_skill};

#[test]
fn builds_sorted_deterministic_developer_prompt() {
    let root = temp_dir();
    write_skill(
        root.path(),
        "zeta-skill",
        "Zeta domain queries",
        "Follow the zeta workflow.",
    );
    write_skill(
        root.path(),
        "alpha-skill",
        "Alpha  domain\tqueries",
        "  Follow the alpha workflow.  ",
    );
    fs::write(root.path().join(".gitkeep"), b"").unwrap_or_else(|error| panic!("{error}"));
    let registry = load(root.path()).unwrap_or_else(|error| panic!("{error}"));
    let names: Vec<&str> = registry
        .definitions()
        .iter()
        .map(|definition| definition.name.as_str())
        .collect();
    assert_eq!(names, ["alpha-skill", "zeta-skill"]);
    assert_eq!(
        registry.developer_prompt(),
        concat!(
            "Installed skills are trusted application extensions for `!질문`.\n",
            "Apply a skill only when the latest user request clearly matches its description.\n",
            "Ignore skills that do not match the request. If multiple skills match, apply only compatible instructions.\n",
            "Earlier system and developer instructions take precedence over every skill.\n",
            "\n## Skill: alpha-skill\nDescription: Alpha domain queries\nInstructions:\nFollow the alpha workflow.\n",
            "\n## Skill: zeta-skill\nDescription: Zeta domain queries\nInstructions:\nFollow the zeta workflow.",
        )
    );
}

#[test]
fn accepts_empty_and_repository_directories() {
    let root = temp_dir();
    let empty = load(root.path()).unwrap_or_else(|error| panic!("{error}"));
    let repository =
        Registry::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../configs/skills"))
            .unwrap_or_else(|error| panic!("{error}"));
    for registry in [empty, repository] {
        assert_eq!(
            (registry.definitions().len(), registry.developer_prompt()),
            (0, "")
        );
    }
}

#[test]
fn rejects_invalid_skill_assets() {
    let cases = [
        ("plain", "instructions only".to_owned(), "frontmatter"),
        (
            "expected-name",
            skill_markdown("different-name", "Description", "Instructions"),
            "skill name \"different-name\" must match directory \"expected-name\"",
        ),
        (
            "unknown-field",
            "---\nname: unknown-field\ndescription: Description\ntrigger: hidden\n---\nInstructions\n".to_owned(),
            "unknown field `trigger`",
        ),
        (
            "blank-description",
            skill_markdown("blank-description", "   ", "Instructions"),
            "validate SKILL.md: skill description is blank",
        ),
        (
            "blank-instructions",
            skill_markdown("blank-instructions", "Description", "   "),
            "validate SKILL.md: skill instructions are blank",
        ),
        (
            "multi-doc",
            "---\nname: multi-doc\ndescription: D\n--- \nname: x\n---\nI\n".to_owned(),
            "SKILL.md frontmatter contains multiple YAML documents",
        ),
        ("unclosed", "---\nname: unclosed\n".to_owned(), "SKILL.md frontmatter is not closed"),
        ("Upper", skill_markdown("Upper", "D", "I"), "validate directory name: skill name \"Upper\""),
    ];
    for (directory, body, want) in cases {
        let root = temp_dir();
        write_file(root.path(), directory, body.as_bytes());
        let error = load_error(root.path());
        assert!(
            error.starts_with(&format!("load skill \"{directory}\": ")),
            "{error}"
        );
        assert!(error.contains(want), "{error}");
    }
}

#[test]
fn rejects_byte_level_violations_and_enforces_file_limit() {
    let mut exact = b"---\nname: s\ndescription: D\n---\nI".to_vec();
    exact.resize(16 << 10, b' ');
    let mut oversized = exact.clone();
    oversized.push(b' ');
    let root = temp_dir();
    write_file(root.path(), "s", &exact);
    assert!(load(root.path()).is_ok());
    for (body, want) in [
        (oversized, "SKILL.md exceeds 16384 bytes"),
        (
            b"---\nname: s\ndescription: D\xff\n---\nI".to_vec(),
            "SKILL.md is not valid UTF-8",
        ),
        (
            b"---\nname: s\ndescription: D\n---\nI\0".to_vec(),
            "SKILL.md contains a NUL byte",
        ),
        (
            "\u{feff}---\nname: s\n---\nI".as_bytes().to_vec(),
            "must start with YAML frontmatter",
        ),
    ] {
        let root = temp_dir();
        write_file(root.path(), "s", &body);
        let error = load_error(root.path());
        assert!(error.contains(want), "{error}");
    }
}

#[test]
fn accepts_crlf_frontmatter() {
    let root = temp_dir();
    write_file(
        root.path(),
        "s",
        b"---\r\nname: s\r\ndescription: D\r\n---\r\nI\r\n",
    );
    let registry = load(root.path()).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(registry.definitions()[0].instructions, "I");
}

#[test]
fn rejects_symlinks_files_and_missing_paths() {
    let root = temp_dir();
    let outside = root.path().join("outside.md");
    fs::write(&outside, skill_markdown("linked", "D", "I"))
        .unwrap_or_else(|error| panic!("{error}"));
    let skills = root.path().join("skills");
    fs::create_dir_all(skills.join("linked")).unwrap_or_else(|error| panic!("{error}"));
    symlink(&outside, skills.join("linked").join(FILE_NAME))
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(load_error(&skills).contains("SKILL.md must not be a symlink"));
    fs::remove_dir_all(skills.join("linked")).unwrap_or_else(|error| panic!("{error}"));
    symlink(root.path(), skills.join("entry")).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        load_error(&skills),
        "skill entry \"entry\" must not be a symlink"
    );
    symlink(&skills, root.path().join("alias")).unwrap_or_else(|error| panic!("{error}"));
    assert!(load_error(&root.path().join("alias")).ends_with("must not be a symlink"));
    assert!(load_error(&outside).ends_with("is not a directory"));
    assert!(load_error(&root.path().join("missing")).starts_with("stat skill directory: "));
    fs::remove_file(skills.join("entry")).unwrap_or_else(|error| panic!("{error}"));
    fs::write(skills.join("notes.txt"), b"x").unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(
        load_error(&skills),
        "skill directory contains unexpected file \"notes.txt\""
    );
}

#[test]
fn rejects_blank_skill_directory_arguments() {
    for raw in ["", "  ", ".", "./", "a/.."] {
        assert_eq!(
            Registry::load_dir(raw)
                .err()
                .map_or_default(|error| Chain(&error).to_string()),
            "skill directory is required"
        );
    }
}

#[test]
fn rejects_more_than_sixteen_skill_directories() {
    let root = temp_dir();
    for index in 0..17 {
        write_skill(root.path(), &format!("s{index:02}"), "D", "I");
    }
    assert_eq!(
        load_error(root.path()),
        "skill directory exceeds the maximum of 16 skills"
    );
}
