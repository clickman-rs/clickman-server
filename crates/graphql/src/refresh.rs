use async_graphql::{Context, Name, Response, SimpleObject, Value};
use chrono::{DateTime, Utc};
use clickman_storage::{AnalyticsRefresh as StoredRefresh, Error, Result, Storage};
use std::{mem, sync::Arc, time::Duration};
use tokio::{
    sync::Mutex,
    time::{self, Instant},
};
use uuid::Uuid;

#[derive(SimpleObject)]
pub(super) struct AnalyticsRefresh {
    id: Uuid,
    status: RefreshStatus,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, async_graphql::Enum)]
enum RefreshStatus {
    Pending,
    Running,
    Completed,
    Failed,
}

#[derive(SimpleObject, serde::Deserialize)]
pub(super) struct SegmentWorkerStatus {
    pending: i64,
    oldest: Option<DateTime<Utc>>,
    building: i64,
    failures: Vec<SegmentBatchFailure>,
}

#[derive(SimpleObject, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SegmentBatchFailure {
    id: Uuid,
    lane: String,
    attempts: i32,
    error: String,
    next_at: Option<DateTime<Utc>>,
}

impl TryFrom<StoredRefresh> for AnalyticsRefresh {
    type Error = Error;
    fn try_from(job: StoredRefresh) -> Result<Self> {
        let status = match job.status.as_str() {
            "pending" => RefreshStatus::Pending,
            "running" => RefreshStatus::Running,
            "completed" => RefreshStatus::Completed,
            "failed" => RefreshStatus::Failed,
            _ => return Err(Error::Invalid("unknown analytics refresh status".into())),
        };
        Ok(Self {
            id: job.id,
            status,
            error: job.error,
        })
    }
}

struct Receipt {
    field: Name,
    project: Uuid,
    job: Uuid,
}

/// A host that executes GraphQL inside a transaction attaches this to the request,
/// then calls `finish` on the pooled store after committing and releasing authorization.
#[derive(Clone, Default)]
pub struct DeferredAnalyticsRefresh(Arc<Mutex<Vec<Receipt>>>);

// Large historical rebuilds can exceed a minute. This only bounds legacy HTTP
// callers waiting on the worker, after any request transaction has ended.
const WAIT: Duration = Duration::from_secs(120);

impl DeferredAnalyticsRefresh {
    pub(super) async fn record(&self, ctx: &Context<'_>, project: Uuid, job: Uuid) {
        self.0.lock().await.push(Receipt {
            field: ctx.item.node.response_key().node.clone(),
            project,
            job,
        });
    }

    pub async fn finish(&self, storage: &Storage, response: &mut Response) {
        let Value::Object(data) = &mut response.data else {
            return;
        };
        let receipts = mem::take(&mut *self.0.lock().await);
        let deadline = Instant::now() + WAIT;
        for receipt in receipts {
            match wait(storage, receipt.project, receipt.job, deadline).await {
                Ok(ready) => {
                    data.insert(receipt.field, Value::Boolean(ready));
                }
                Err(error) => {
                    // Unverified receipts still contain false; sibling mutations already committed.
                    tracing::error!(%error, "cannot read analytics refresh status after commit");
                    response.extensions.insert(
                        "analyticsRefreshStatusUnavailable".into(),
                        Value::Boolean(true),
                    );
                    return;
                }
            }
        }
    }
}

pub(super) async fn wait_standalone(storage: &Storage, project: Uuid, job: Uuid) -> Result<bool> {
    wait(storage, project, job, Instant::now() + WAIT).await
}

async fn wait(storage: &Storage, project: Uuid, job: Uuid, deadline: Instant) -> Result<bool> {
    time::timeout_at(deadline, async {
        loop {
            let Some(record) = storage.analytics_refresh(project, job).await? else {
                return Ok(false);
            };
            match AnalyticsRefresh::try_from(record)?.status {
                RefreshStatus::Completed => return Ok(true),
                RefreshStatus::Failed => return Ok(false),
                RefreshStatus::Pending | RefreshStatus::Running => {
                    time::sleep(Duration::from_millis(300)).await;
                }
            }
        }
    })
    .await
    .unwrap_or(Ok(false))
}
