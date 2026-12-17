use std::fmt;
use std::sync::Arc;

use tokio::sync::Semaphore;

use super::error::GenerateError;
use super::render::Renderer;
use super::resolver::SymbolResolver;
use super::snapshot::{MarketData, SnapshotBuilder};

pub const MAX_CONCURRENT_RENDERS: usize = 2;

pub struct CardGenerator<R, D> {
    builder: SnapshotBuilder<R, D>,
    renderer: Renderer,
    renders: Arc<Semaphore>,
}

impl<R, D> fmt::Debug for CardGenerator<R, D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CardGenerator")
            .field("renderer", &self.renderer)
            .finish_non_exhaustive()
    }
}

impl<R: SymbolResolver, D: MarketData> CardGenerator<R, D> {
    pub fn new(builder: SnapshotBuilder<R, D>, renderer: Renderer) -> Self {
        Self {
            builder,
            renderer,
            renders: Arc::new(Semaphore::new(MAX_CONCURRENT_RENDERS)),
        }
    }

    pub async fn generate(&self, query: &str) -> Result<Vec<u8>, GenerateError> {
        let snapshot = self
            .builder
            .build(query)
            .await
            .map_err(GenerateError::Snapshot)?;
        let permit = Arc::clone(&self.renders)
            .acquire_owned()
            .await
            .expect("stock render semaphore is never closed");
        let renderer = self.renderer.clone();
        tokio::task::spawn_blocking(move || {
            let image = renderer.render(&snapshot);
            drop(permit);
            image
        })
        .await
        .map_err(GenerateError::RenderTask)?
        .map_err(GenerateError::Render)
    }
}
