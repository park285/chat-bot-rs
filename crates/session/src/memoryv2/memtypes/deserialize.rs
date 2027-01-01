use chatbot_platform::jsonstrict::JsonObject;
use serde::{Deserialize, Deserializer};

pub(super) fn nullable_elements<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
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

pub(super) fn nullable_objects<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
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

pub(super) fn optional_object<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<JsonObject<T>>::deserialize(deserializer)?.map(|JsonObject(value)| value))
}
