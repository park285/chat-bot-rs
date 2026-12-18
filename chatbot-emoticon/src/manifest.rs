use chatbot_platform::errorchain::Chain;
use chatbot_platform::jsonstrict::{self, JsonObject};
use serde::{Deserialize, Deserializer};

use super::{Error, MAX_MANIFEST_CATEGORIES, MAX_MANIFEST_ITEMS};

#[derive(Default, Deserialize)]
pub struct Manifest {
    #[serde(default, deserialize_with = "nullable")]
    pub version: i64,
    #[serde(default, deserialize_with = "nullable", rename = "pack")]
    _pack: String,
    #[serde(default, deserialize_with = "nullable")]
    pub command: String,
    #[serde(default, deserialize_with = "nullable")]
    pub categories: Vec<JsonObject<CategorySpec>>,
    #[serde(default, deserialize_with = "nullable")]
    pub items: Vec<JsonObject<ItemSpec>>,
}

#[derive(Default, Deserialize)]
pub struct CategorySpec {
    #[serde(default, deserialize_with = "nullable")]
    pub name: String,
    #[serde(default, deserialize_with = "nullable")]
    pub aliases: Vec<String>,
    #[serde(default, deserialize_with = "nullable", rename = "description")]
    _description: String,
}

#[derive(Default, Deserialize)]
pub struct ItemSpec {
    #[serde(default, deserialize_with = "nullable")]
    pub key: String,
    #[serde(default, deserialize_with = "nullable")]
    pub category: String,
    #[serde(default, deserialize_with = "nullable")]
    pub file: String,
    #[serde(default, deserialize_with = "nullable", rename = "text")]
    _text: String,
}

fn nullable<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

impl Manifest {
    pub fn decode(raw: &[u8]) -> Result<Self, Error> {
        let invalid = |error: serde_json::Error| {
            Error::InvalidManifest(format!("decode json: {error}", error = Chain(&error)))
        };
        let manifest = match jsonstrict::from_slice::<Option<JsonObject<Self>>>(raw) {
            Ok(Some(JsonObject(manifest))) => manifest,
            Ok(None) => Self::default(),
            Err(error) => return Err(invalid(error)),
        };
        manifest.within_limits()
    }

    fn within_limits(self) -> Result<Self, Error> {
        if self.items.len() > MAX_MANIFEST_ITEMS {
            return Err(Error::InvalidManifest(format!(
                "items exceed {MAX_MANIFEST_ITEMS}"
            )));
        }
        if self.categories.len() > MAX_MANIFEST_CATEGORIES {
            return Err(Error::InvalidManifest(format!(
                "categories exceed {MAX_MANIFEST_CATEGORIES}"
            )));
        }
        Ok(self)
    }
}
