use super::*;
use sea_orm::QueryResult;

#[derive(Clone, Debug)]
pub struct AnalyticsRefresh {
    pub id: Uuid,
    pub status: String,
    pub error: Option<String>,
}
fn refresh(r: QueryResult) -> Result<AnalyticsRefresh> {
    Ok(AnalyticsRefresh {
        id: r.try_get("", "id")?,
        status: r.try_get("", "status")?,
        error: r.try_get("", "error")?,
    })
}

impl Storage {
    pub async fn request_analytics_refresh(&self, p: Uuid) -> Result<AnalyticsRefresh> {
        self.enqueue_refresh(p, true, false).await
    }
    pub async fn request_legacy_analytics_refresh(&self, p: Uuid) -> Result<AnalyticsRefresh> {
        self.enqueue_refresh(p, true, true).await
    }
    /// Cron and operator requests share a durable report claim. A minute tick
    /// refreshes snapshots and rotation without rebuilding every segment.
    pub async fn schedule_reports(&self, p: Uuid) -> Result<()> {
        self.enqueue_refresh(p, false, false).await.map(|_| ())
    }

    async fn enqueue_refresh(&self, p: Uuid, full: bool, extend: bool) -> Result<AnalyticsRefresh> {
        let tx = self.connection().begin().await?;
        tx.execute_raw(sql(
            "SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text,956))",
            vec![p.into()],
        ))
        .await?;
        let existing=tx.query_one_raw(sql("SELECT id,status,error,(data->>'full_refresh')::boolean AS full_refresh FROM clickman_worker_jobs WHERE kind='refresh' AND project_id=$1 AND status IN ('pending','running') FOR UPDATE",vec![p.into()])).await?;
        let (job, build) = if let Some(row) = existing {
            let upgrade = full && !row.try_get::<bool>("", "full_refresh")?;
            let job = refresh(row)?;
            if extend || upgrade {
                tx.execute_raw(sql("UPDATE clickman_worker_jobs SET data=data||jsonb_build_object('full_refresh',(data->>'full_refresh')::boolean OR $2::boolean,'requested_through',clock_timestamp(),'reports_done',false),next_at=CASE WHEN (data->>'reports_done')::boolean THEN clock_timestamp() ELSE next_at END WHERE id=$1",vec![job.id.into(),full.into()])).await?;
            }
            (job, upgrade)
        } else {
            let id = Uuid::now_v7();
            tx.execute_raw(sql("INSERT INTO clickman_worker_jobs(id,project_id,kind,data) VALUES($1,$2,'refresh',jsonb_build_object('full_refresh',$3::boolean,'requested_through',clock_timestamp(),'reports_done',false))",vec![id.into(),p.into(),full.into()])).await?;
            (
                AnalyticsRefresh {
                    id,
                    status: "pending".into(),
                    error: None,
                },
                full,
            )
        };
        if build {
            tx.execute_raw(sql("INSERT INTO clickman_worker_jobs(project_id,segment_id,kind,data) SELECT project_id,id,'build',jsonb_build_object('revision',revision) FROM clickman_segments WHERE project_id=$1 AND enabled ORDER BY id ON CONFLICT DO NOTHING",vec![p.into()])).await?;
        }
        tx.commit().await?;
        Ok(job)
    }
    pub async fn analytics_refresh(&self, p: Uuid, id: Uuid) -> Result<Option<AnalyticsRefresh>> {
        self.connection().query_one_raw(sql("SELECT id,status,error FROM clickman_worker_jobs WHERE kind='refresh' AND project_id=$1 AND id=$2",vec![p.into(),id.into()])).await?.map(refresh).transpose()
    }
    /// A renewable report claim; generation of reports holds no API transaction.
    /// After a crash it is safe to regenerate the same snapshots.
    pub async fn run_refresh(&self, p: Uuid, now: DateTime<Utc>) -> Result<bool> {
        let claim=self.connection().query_one_raw(sql("UPDATE clickman_worker_jobs SET status='running',data=jsonb_set(data,'{claimed_through}',data->'requested_through'),attempts=attempts+1,next_at=clock_timestamp()+interval '90 seconds'
         WHERE project_id=$1 AND status IN ('pending','running') AND kind='refresh' AND NOT (data->>'reports_done')::boolean AND next_at<=clock_timestamp() RETURNING id,attempts",vec![p.into()])).await?;
        if let Some(row) = claim {
            let id: Uuid = row.try_get("", "id")?;
            let attempts: i32 = row.try_get("", "attempts")?;
            let run = async {
                self.rotate(p, now).await?;
                self.prune(p, now).await?;
                self.refresh_reports(p, now).await?;
                if self.segment_mode(p).await? != "live" {
                    self.evaluate_segments_reference(p, now).await?;
                }
                Ok::<_, Error>(())
            };
            let outcome = tokio::time::timeout(std::time::Duration::from_secs(75), run).await;
            let err = match outcome {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e.to_string()),
                Err(_) => Some("report refresh timed out".into()),
            };
            if let Some(message) = err {
                tracing::error!(project=%p,job=%id,error=%message,"analytics refresh failed");
                self.connection().execute_raw(sql("UPDATE clickman_worker_jobs SET status=CASE WHEN attempts>=5 THEN 'failed' ELSE 'pending' END,error=$3,next_at=clock_timestamp()+interval '1 second'*(1<<attempts) WHERE id=$1 AND attempts=$2",vec![id.into(),attempts.into(),"Report generation failed. See the worker log for the job ID.".into()])).await?;
            } else {
                self.connection().execute_raw(sql("UPDATE clickman_worker_jobs SET data=jsonb_set(data,'{reports_done}',to_jsonb((data->>'claimed_through')::timestamptz >= (data->>'requested_through')::timestamptz)),next_at=clock_timestamp(),error=NULL WHERE id=$1 AND attempts=$2",vec![id.into(),attempts.into()])).await?;
            }
        }
        let count=self.connection().execute_raw(sql("UPDATE clickman_worker_jobs r SET status='completed' WHERE project_id=$1 AND status='running' AND r.kind='refresh' AND (r.data->>'reports_done')::boolean
            AND (NOT (r.data->>'full_refresh')::boolean OR EXISTS(SELECT FROM clickman_projects m WHERE m.id=r.project_id AND COALESCE(m.settings->>'segment_mode','live')='legacy') OR (NOT EXISTS(SELECT FROM clickman_worker_jobs b WHERE b.kind='build' AND b.project_id=r.project_id)
            AND NOT EXISTS(SELECT FROM clickman_segment_entries t JOIN clickman_segments s ON NOT t.published AND s.id=t.segment_id AND s.revision=t.revision AND s.enabled JOIN clickman_projects m ON m.id=t.project_id AND COALESCE(m.settings->>'segment_mode','live')='live' WHERE t.project_id=r.project_id AND t.created_at<=(r.data->>'requested_through')::timestamptz)
            AND NOT EXISTS(SELECT FROM clickman_segment_facts f WHERE f.project_id=r.project_id AND f.pending AND f.accepted_at<=(r.data->>'requested_through')::timestamptz)
            AND NOT EXISTS(SELECT FROM clickman_segment_members st JOIN clickman_segments s ON st.candidate AND s.id=st.segment_id AND s.enabled AND s.revision=st.revision WHERE st.project_id=r.project_id AND st.due_at<=(r.data->>'requested_through')::timestamptz)))",vec![p.into()])).await?.rows_affected();
        self.connection().execute_raw(sql("UPDATE clickman_worker_jobs r SET status='failed',error=w.error FROM clickman_worker_jobs w WHERE w.kind='lane' AND r.kind='refresh' AND r.project_id=$1 AND r.project_id=w.project_id AND w.next_at IS NULL AND r.status IN ('pending','running')",vec![p.into()])).await?;
        Ok(count > 0)
    }
}
