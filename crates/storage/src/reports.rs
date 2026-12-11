use crate::{Error, MetadataStore, Result, connection::Connection, entities::report, sql};
use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, QueryOrder, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub key: String,
    pub result: Value,
    pub computed_at: DateTime<Utc>,
}

impl MetadataStore {
    pub async fn reports(&self, project: Uuid) -> Result<Vec<Report>> {
        self.filtered_reports(project, None).await
    }

    /// None returns all snapshots; an explicit empty key list returns none.
    /// Filter in the database before transferring potentially large results.
    pub async fn filtered_reports(
        &self,
        project: Uuid,
        keys: Option<&[String]>,
    ) -> Result<Vec<Report>> {
        let mut query = report::Entity::find().filter(report::Column::ProjectId.eq(project));
        if let Some(keys) = keys {
            if keys.len() > 32
                || keys.iter().any(|key| {
                    key.is_empty() || key.len() > 200 || key.chars().any(char::is_control)
                })
            {
                return Err(Error::Invalid(
                    "choose up to 32 report keys of 1..200 bytes without control characters".into(),
                ));
            }
            if keys.is_empty() {
                return Ok(Vec::new());
            }
            query = query.filter(report::Column::Key.is_in(keys.iter().cloned()));
        }
        Ok(query
            .order_by_asc(report::Column::Key)
            .all(&self.db)
            .await?
            .into_iter()
            .map(|record| Report {
                key: record.key,
                result: record.result,
                computed_at: record.computed_at,
            })
            .collect())
    }
}

pub(crate) async fn revision(db: &impl ConnectionTrait, project: Uuid) -> Result<i64> {
    Ok(db
        .query_one_raw(sql(
            "SELECT report_revision FROM clickman_projects WHERE id=$1",
            vec![project.into()],
        ))
        .await?
        .ok_or_else(|| Error::Invalid("project not found".into()))?
        .try_get("", "report_revision")?)
}

pub(crate) async fn publish(
    db: &Connection,
    project: Uuid,
    revision: i64,
    results: Map<String, Value>,
    now: DateTime<Utc>,
) -> Result<()> {
    let tx = db.begin().await?;
    // Erasure, identity merges and funnel edits invalidate snapshots. A stale
    // calculation must never put an erased actor or a deleted funnel back on screen.
    let current: i64 = tx
        .query_one_raw(sql(
            "SELECT report_revision FROM clickman_projects WHERE id=$1 FOR SHARE",
            vec![project.into()],
        ))
        .await?
        .ok_or_else(|| Error::Invalid("project not found".into()))?
        .try_get("", "report_revision")?;
    if revision != current {
        return Err(Error::Invalid(
            "Report inputs changed during the calculation. Retry the refresh.".into(),
        ));
    }
    tx.execute_raw(sql(
        "INSERT INTO clickman_reports(project_id,key,result,computed_at)
         SELECT $1,key,value,$3 FROM jsonb_each($2) ORDER BY key
         ON CONFLICT(project_id,key) DO UPDATE SET result=EXCLUDED.result,computed_at=EXCLUDED.computed_at
         WHERE clickman_reports.computed_at <= EXCLUDED.computed_at",
        vec![project.into(), Value::Object(results).into(), now.into()],
    )).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Storage;
    use serde_json::json;
    use std::sync::Arc;

    async fn project() -> (Storage, Uuid) {
        assert_eq!(std::env::var("CLICKMAN_TEST_OWNED").as_deref(), Ok("1"));
        let store = Storage::connect(&std::env::var("TEST_DATABASE_URL").unwrap(), 3)
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let id = store
            .create_project(&format!("report-{}", Uuid::new_v4()), "Report")
            .await
            .unwrap()
            .id;
        (store, id)
    }

    #[tokio::test]
    #[ignore = "requires owned PostgreSQL"]
    async fn a_calculation_started_before_erasure_cannot_publish_its_old_counts() {
        let (store, project) = project().await;
        store.connection().execute_raw(sql(
            "INSERT INTO clickman_actors(project_id,external_id,first_seen_on) VALUES($1,'erased-actor',CURRENT_DATE)",
            vec![project.into()],
        )).await.unwrap();
        let snapshot = revision(store.connection(), project).await.unwrap();
        assert!(
            store
                .erase(project, "erased-actor", Utc::now())
                .await
                .unwrap()
        );
        let old = Map::from_iter([("events".into(), json!({"actors":1}))]);
        let failure = publish(&store.db, project, snapshot, old, Utc::now())
            .await
            .unwrap_err();
        assert!(
            failure.to_string().contains("Report inputs changed"),
            "{failure}"
        );
        assert!(store.reports(project).await.unwrap().is_empty());
    }

    #[tokio::test]
    #[ignore = "requires owned PostgreSQL"]
    async fn a_scoped_storage_caller_can_still_roll_back_its_refresh() {
        let (store, project) = project().await;
        let transaction = Arc::new(store.connection().begin().await.unwrap());
        let scoped = store.in_transaction(transaction.clone()).unwrap();
        scoped.refresh_reports(project, Utc::now()).await.unwrap();
        assert_eq!(scoped.reports(project).await.unwrap().len(), 3);
        assert!(store.reports(project).await.unwrap().is_empty());
        drop(scoped);
        Arc::into_inner(transaction)
            .unwrap()
            .rollback()
            .await
            .unwrap();
        assert!(store.reports(project).await.unwrap().is_empty());
    }
}
