mod budget;
mod patch;
mod state;
mod timestamp;

#[cfg(test)]
mod tests;

use chatbot_platform::jsonstrict::{JsonObject, nullable};
use serde::{Deserialize, Deserializer};

pub use budget::{BudgetPolicy, Thresholds};
pub use patch::{
    ExistingIndex, GoalPatch, IndexEntry, Patch, PatchArtifact, PatchDecision, PatchItem,
    PatchOpenItem,
};
pub use state::{
    ArtifactItem, CanonicalState, DecisionItem, GoalField, Item, OpenItem, RecentMeta,
    RequestUsage, Role, Snapshot, StateMeta, Turn,
};
pub use timestamp::{Timestamp, TimestampError};

fn nullable_elements<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    let elements = Option::<Vec<Option<T>>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(elements
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect())
}

fn nullable_objects<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    let elements =
        Option::<Vec<Option<JsonObject<T>>>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(elements
        .into_iter()
        .map(|element| element.map_or_else(T::default, |JsonObject(value)| value))
        .collect())
}

fn optional_object<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<JsonObject<T>>::deserialize(deserializer)?.map(|JsonObject(value)| value))
}
