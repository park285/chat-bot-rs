use super::memtypes::{ArtifactItem, CanonicalState, DecisionItem, Item, OpenItem};
use super::rank::{Ranked, sorted};

const SECTION_LIMIT: usize = 10;

pub fn render_brief(state: &CanonicalState) -> String {
    let mut brief = String::new();
    if let Some(goal) = &state.session_goal {
        let text = goal.text.trim();
        if !text.is_empty() {
            brief.push_str("[세션 목표]\n- ");
            brief.push_str(text);
            brief.push_str("\n\n");
        }
    }
    push_section(
        &mut brief,
        "[확인된 사실]",
        &active_lines(&state.facts, |item: &Item| item.text.clone()),
    );
    push_section(
        &mut brief,
        "[활성 제약]",
        &active_lines(&state.constraints, |item: &Item| item.text.clone()),
    );
    push_section(
        &mut brief,
        "[확정 결정]",
        &active_lines(&state.decisions, decision_line),
    );
    push_section(
        &mut brief,
        "[열린 항목]",
        &active_lines(&state.open_items, open_item_line),
    );
    push_section(
        &mut brief,
        "[중요 기술 식별자]",
        &active_lines(&state.artifacts, artifact_line),
    );
    brief.trim().to_owned()
}

fn push_section(brief: &mut String, title: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    brief.push_str(title);
    brief.push('\n');
    for line in lines {
        brief.push_str("- ");
        brief.push_str(line);
        brief.push('\n');
    }
    brief.push('\n');
}

fn active_lines<T: Ranked>(items: &[T], line: impl Fn(&T) -> String) -> Vec<String> {
    sorted(items)
        .iter()
        .filter(|item| item.is_active())
        .take(SECTION_LIMIT)
        .map(line)
        .collect()
}

fn decision_line(item: &DecisionItem) -> String {
    if item.topic.trim().is_empty() {
        item.decision.clone()
    } else {
        format!("{}: {}", item.topic, item.decision)
    }
}

fn open_item_line(item: &OpenItem) -> String {
    if item.owner.trim().is_empty() {
        item.item.text.clone()
    } else {
        format!("({}) {}", item.owner, item.item.text)
    }
}

fn artifact_line(item: &ArtifactItem) -> String {
    if item.name.trim().is_empty() {
        item.value.clone()
    } else {
        format!("{} ({}): {}", item.name, item.kind, item.value)
    }
}
