use crate::prompt::{MAX_RENDERED_BYTES, Template, TemplateError};

fn parse(source: &str) -> Template<'_> {
    Template::parse(source).expect("template")
}

#[test]
fn renders_values_and_unescapes_braces() {
    let rendered = parse("Hello {{name}} {user}").render(&[("user", "Alice")]);
    assert_eq!(rendered.as_deref(), Ok("Hello {name} Alice"));
}

#[test]
fn inserts_values_without_expanding_them() {
    let rendered = parse("{a}|{b}|{a}").render(&[("a", "{b}"), ("b", "}}{{")]);
    assert_eq!(rendered.as_deref(), Ok("{b}|}}{{|{b}"));
}

#[test]
fn rejects_malformed_placeholders() {
    for (source, error) in [
        ("{name", TemplateError::UnclosedPlaceholder { at: 0 }),
        ("name}", TemplateError::UnexpectedClose { at: 4 }),
        ("broken }", TemplateError::UnexpectedClose { at: 7 }),
        ("{ name }", TemplateError::InvalidName { at: 0 }),
        ("{}", TemplateError::InvalidName { at: 0 }),
        ("ok {1name}", TemplateError::InvalidName { at: 3 }),
        ("{a{b}", TemplateError::InvalidName { at: 0 }),
        ("{이름}", TemplateError::InvalidName { at: 0 }),
    ] {
        assert_eq!(Template::parse(source), Err(error), "{source:?}");
    }
}

#[test]
fn requires_exactly_the_template_values() {
    assert_eq!(
        parse("{missing}").render(&[]),
        Err(TemplateError::MissingValue("missing".to_owned()))
    );
    let template = parse("Hello {name}");
    assert_eq!(
        template.render(&[("name", "Alice"), ("extra", "dropped")]),
        Err(TemplateError::UnusedValue("extra".to_owned()))
    );
    assert_eq!(
        template.render(&[("name", "Alice"), ("name", "Bob")]),
        Err(TemplateError::DuplicateValue("name".to_owned()))
    );
}

#[test]
fn lists_sorted_unique_variables() {
    let template = parse("<task>{task}</task>\n{{escaped}}\n<context>{context}</context>\n{task}");
    assert_eq!(template.variables(), ["context", "task"]);
    assert_eq!(parse("plain {{text}}").variables(), [] as [&str; 0]);
}

#[test]
fn static_render_rejects_placeholders() {
    assert_eq!(
        parse("plain text {{ok}}").render_static().as_deref(),
        Ok("plain text {ok}")
    );
    assert_eq!(
        parse("contains {name}").render_static(),
        Err(TemplateError::Placeholder("name".to_owned()))
    );
}

#[test]
fn refuses_output_over_the_size_limit() {
    let value = "x".repeat(MAX_RENDERED_BYTES / 2);
    let rendered = parse("{a}{a}{a}").render(&[("a", &value)]);
    assert_eq!(
        rendered,
        Err(TemplateError::TooLarge {
            bytes: value.len() * 3
        })
    );
}

#[test]
fn renders_output_at_the_size_limit() {
    let value = "x".repeat(MAX_RENDERED_BYTES - 2);
    let rendered = parse("<{a}>").render(&[("a", &value)]).expect("rendered");
    assert_eq!(rendered.len(), MAX_RENDERED_BYTES);
}
