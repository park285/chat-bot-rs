use chatbot_platform::yamldoc::UniqueMap;
use serde::Deserialize;

#[derive(Debug, Default)]
pub struct Present<T> {
    pub present: bool,
    pub value: T,
}

impl<'de, T: Deserialize<'de> + Default> Deserialize<'de> for Present<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::<T>::deserialize(deserializer).map(|value| Self {
            present: true,
            value: value.unwrap_or_default(),
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawRulepack {
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub kind: Present<String>,
    #[serde(default)]
    pub policy: Present<RawPolicy>,
    #[serde(default)]
    pub rules: Present<Vec<RawRule>>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawPolicy {
    #[serde(default)]
    pub review_threshold: Option<f64>,
    #[serde(default)]
    pub block_threshold: Option<f64>,
    #[serde(default)]
    pub min_block_families: Option<i64>,
    #[serde(default)]
    pub segment_multipliers: Option<UniqueMap<f64>>,
    #[serde(default)]
    pub view_multipliers: Option<UniqueMap<f64>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub family: String,
    #[serde(default, rename = "type")]
    pub rule_type: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub view: String,
    #[serde(default)]
    pub segments: Vec<String>,
    #[serde(default)]
    pub pattern: String,
    #[serde(default)]
    pub phrases: Vec<String>,
    #[serde(default)]
    pub weight: f64,
    #[serde(default)]
    pub match_mode: String,
    #[serde(default)]
    pub max_occurrences: i64,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub sentence_break: i64,
}
