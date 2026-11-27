use crate::{Error, MetadataStore, Result, lock_project, sql};
use chrono::{DateTime, Utc};
use clickman_protocol::Catalog;
use sea_orm::{ConnectionTrait, QueryResult, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

/// The event catalog a project source declared last (docs/PROTOCOL.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedCatalog {
    pub source: String,
    pub catalog: Catalog,
    pub saved_at: DateTime<Utc>,
}

fn row(r: QueryResult) -> Result<SavedCatalog> {
    Ok(SavedCatalog {
        source: r.try_get("", "source")?,
        // Stored catalogs were validated on save; reading checks the shape only
        // so that later rules, such as a new standard event, keep them readable.
        catalog: serde_json::from_value(r.try_get::<Value>("", "catalog")?)
            .map_err(|e| Error::Invalid(format!("stored catalog is unreadable: {e}")))?,
        saved_at: r.try_get("", "saved_at")?,
    })
}

/// Sources follow the write key and server tracking rule.
fn check_source(source: &str) -> Result<()> {
    if source.trim().is_empty() || source.len() > 200 {
        Err(Error::Invalid(
            "invalid_source: source must contain 1..200 bytes".into(),
        ))
    } else {
        Ok(())
    }
}

async fn load(db: &impl ConnectionTrait, project: Uuid) -> Result<Vec<SavedCatalog>> {
    db.query_all_raw(sql(
        "SELECT source,catalog,saved_at FROM clickman_catalogs WHERE project_id=$1 ORDER BY source",
        vec![project.into()],
    ))
    .await?
    .into_iter()
    .map(row)
    .collect()
}

impl MetadataStore {
    /// Every source catalog of the project, ordered by source.
    pub async fn catalogs(&self, project: Uuid) -> Result<Vec<SavedCatalog>> {
        load(&self.db, project).await
    }

    /// Validates `catalog` and replaces the catalog of `source`. Refusals are
    /// `Error::Invalid` messages that start with the reason code, such as
    /// `invalid_name: …` or `catalog_breaks_funnels: export_started`: an event
    /// that some catalog of the project declared before and none declares
    /// after the save must not be a step of a saved funnel. Events nobody
    /// declared never block.
    pub async fn save_catalog(
        &self,
        project: Uuid,
        source: &str,
        catalog: Value,
        now: DateTime<Utc>,
    ) -> Result<SavedCatalog> {
        check_source(source)?;
        let catalog = Catalog::parse(&catalog).map_err(|e| Error::Invalid(e.to_string()))?;
        let tx = self.db.begin().await?;
        // The funnel save lock: no funnel can gain a step while this checks.
        lock_project(&tx, project).await?;
        let saved = load(&tx, project).await?;
        let before: BTreeSet<&str> = saved
            .iter()
            .flat_map(|saved| saved.catalog.event_names())
            .collect();
        let after: BTreeSet<&str> = saved
            .iter()
            .filter(|saved| saved.source != source)
            .flat_map(|saved| saved.catalog.event_names())
            .chain(catalog.event_names())
            .collect();
        if before.difference(&after).next().is_some() {
            let funnels = crate::management::load_funnels(&tx, project).await?;
            let steps: BTreeSet<&str> = funnels
                .iter()
                .flat_map(|funnel| funnel.steps.iter().flat_map(|step| step.events()))
                .collect();
            let broken: Vec<&str> = before
                .difference(&after)
                .filter(|name| steps.contains(*name))
                .copied()
                .collect();
            if !broken.is_empty() {
                return Err(Error::Invalid(format!(
                    "catalog_breaks_funnels: {}",
                    broken.join(", ")
                )));
            }
        }
        let stored = tx
            .query_one_raw(sql(
                "INSERT INTO clickman_catalogs(project_id,source,catalog,saved_at) VALUES($1,$2,$3,$4)
                 ON CONFLICT(project_id,source) DO UPDATE SET catalog=EXCLUDED.catalog,saved_at=EXCLUDED.saved_at
                 RETURNING saved_at",
                vec![
                    project.into(),
                    source.into(),
                    catalog.to_value().into(),
                    now.into(),
                ],
            ))
            .await?
            .expect("upsert returns the saved row");
        let saved_at = stored.try_get("", "saved_at")?;
        tx.commit().await?;
        Ok(SavedCatalog {
            source: source.into(),
            catalog,
            saved_at,
        })
    }
}
