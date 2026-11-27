use crate::Engine;
use chrono::Utc;
use clickman_storage::Result;
use serde_json::Value;
use uuid::Uuid;

impl Engine {
    /// Replaces the event catalog of a project source, as the `saveCatalog`
    /// mutation does, for a host that already authorized the project (for
    /// example its own catalog at startup). Refusals are
    /// `clickman_storage::Error::Invalid` messages that start with the reason
    /// code of docs/PROTOCOL.md, or `catalog_breaks_funnels`.
    pub async fn save_catalog(&self, project: Uuid, source: &str, catalog: Value) -> Result<()> {
        self.storage
            .save_catalog(project, source, catalog, Utc::now())
            .await
            .map(drop)
    }
}
