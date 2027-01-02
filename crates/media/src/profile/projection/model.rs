use super::super::history::NicknameMatch;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchSnapshot {
    pub complete: bool,
    pub durable_head: i64,
    pub query: String,
    pub matches: Vec<NicknameMatch>,
}
