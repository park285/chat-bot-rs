mod budget;
mod patch;
mod state;
mod timestamp;
mod wire;

#[cfg(test)]
mod tests;

use chatbot_platform::jsonstrict::JsonObject;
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

pub fn exact_f64(value: i64) -> f64 {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = value.to_le_bytes();
    let low = f64::from(u32::from_le_bytes([b0, b1, b2, b3]));
    let high = f64::from(i32::from_le_bytes([b4, b5, b6, b7]));
    high.mul_add(4_294_967_296.0, low)
}

fn nullable<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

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
