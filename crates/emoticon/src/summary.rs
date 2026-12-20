#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeySummary {
    pub key: String,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategorySummary {
    pub command: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub image_count: usize,
    pub keys: Vec<KeySummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogSummary {
    pub pack: String,
    pub command: String,
    pub total_count: usize,
    pub key_count: usize,
    pub categories: Vec<CategorySummary>,
}
