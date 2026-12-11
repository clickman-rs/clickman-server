use super::*;
#[derive(Clone, Copy, Debug)]
pub struct SegmentBatch {
    pub id: Uuid,
    pub project: Uuid,
    pub lane: WorkerLane,
    pub(crate) lease: Uuid,
}

impl Storage {
    /// A logical batch has one durable ID independent of the consuming process.
    /// The token changes on redelivery and cannot acknowledge a later lease.
    pub async fn claim_segment_batch(
        &self,
        p: Uuid,
        lane: WorkerLane,
        now: DateTime<Utc>,
    ) -> Result<Option<SegmentBatch>> {
        let tx = self.connection().begin().await?;
        let key = lane.key();
        let shard = match lane {
            WorkerLane::Live(s) => s,
            WorkerLane::Build => -1,
        };
        let due=tx.query_one_raw(sql("SELECT 1 FROM clickman_projects m WHERE m.id=$1 AND COALESCE(m.settings->>'segment_mode','live')<>'legacy' AND clickman_lane_ready($1,$2,$4)
            AND CASE WHEN $3::bigint>=0 THEN EXISTS(SELECT FROM clickman_segment_facts WHERE project_id=$1 AND pending AND actor_id % 4=$3)
                OR EXISTS(SELECT FROM clickman_segment_members st JOIN clickman_segments s ON st.candidate AND s.id=st.segment_id AND s.revision=st.revision AND s.enabled WHERE st.project_id=$1 AND st.actor_id % 4=$3 AND st.due_at<=$4)
            ELSE (EXISTS(SELECT FROM clickman_worker_jobs WHERE kind='build' AND project_id=$1) OR EXISTS(SELECT FROM clickman_segment_sources WHERE project_id=$1 AND phase IN ('raw','archive'))
                OR (COALESCE(m.settings->>'segment_mode','live')='live' AND EXISTS(SELECT FROM clickman_segment_entries t JOIN clickman_segments s ON NOT t.published AND s.id=t.segment_id AND s.ready_revision=t.revision AND s.revision=t.revision AND s.enabled WHERE t.project_id=$1)))
                AND NOT EXISTS(SELECT FROM clickman_campaign_action_runs j JOIN clickman_events e ON e.campaign_seq=j.event_seq JOIN clickman_campaigns c ON c.id=j.campaign_id AND c.state IN ('active','closed') WHERE j.project_id=$1 AND j.status='pending' AND j.next_attempt_at<$4-interval '2 seconds' AND j.depends_on IS NULL AND e.origin='host' AND j.definition->>'requires' IS NULL)
            END",vec![p.into(),key.clone().into(),i64::from(shard).into(),now.into()])).await?;
        if due.is_none() {
            return Ok(None);
        }
        let lease = Uuid::new_v4();
        let row=tx.query_one_raw(sql("INSERT INTO clickman_worker_jobs(kind,project_id,lane,lease,lease_until) VALUES('lane',$1,$2,$3,clock_timestamp()+interval '8 seconds')
          ON CONFLICT(project_id,lane) DO UPDATE SET lease=excluded.lease,lease_until=excluded.lease_until WHERE clickman_worker_jobs.lease_until<=clock_timestamp() AND clickman_worker_jobs.next_at IS NOT NULL AND (clickman_worker_jobs.attempts=0 OR clickman_worker_jobs.next_at<=clock_timestamp()) RETURNING id",vec![p.into(),key.into(),lease.into()])).await?;
        tx.commit().await?;
        row.map(|r| {
            Ok(SegmentBatch {
                id: r.try_get("", "id")?,
                project: p,
                lane,
                lease,
            })
        })
        .transpose()
    }
    pub async fn process_segment_batch(&self, b: SegmentBatch, now: DateTime<Utc>) -> Result<bool> {
        match self
            .segment_page_inner(b.project, b.lane, Some(b), now)
            .await
        {
            Err(Error::WorkerBusy) => {
                // The page transaction has rolled back. Keep its identity and yield
                // to the overlapping page without using one of its failure attempts.
                self.connection().execute_raw(sql("UPDATE clickman_worker_jobs SET lease_until=clock_timestamp()+interval '75 milliseconds' WHERE id=$1 AND lease=$2",vec![b.id.into(),b.lease.into()])).await?;
                Ok(false)
            }
            outcome => outcome,
        }
    }
    pub async fn fail_segment_batch(&self, b: SegmentBatch) -> Result<()> {
        self.connection().execute_raw(sql("UPDATE clickman_worker_jobs SET lease_until=clock_timestamp(),
          attempts=attempts+1,error=$3,next_at=CASE WHEN attempts<7 THEN clock_timestamp()+interval '1 second'*(1<<attempts) END
          WHERE id=$1 AND lease=$2",vec![b.id.into(),b.lease.into(),"Segment processing failed. See the worker log for the work ID.".into()])).await?;
        Ok(())
    }
}

impl Storage {
    pub async fn segment_worker_status(&self, p: Uuid) -> Result<Value> {
        let r=self.connection().query_one_raw(sql("SELECT jsonb_build_object(
          'pending',(SELECT count(*) FROM clickman_segment_facts WHERE project_id=$1 AND pending),
          'oldest',(SELECT min(accepted_at) FROM clickman_segment_facts WHERE project_id=$1 AND pending),
          'building',(SELECT count(*) FROM clickman_worker_jobs WHERE kind='build' AND project_id=$1),
          'failures',COALESCE((SELECT jsonb_agg(jsonb_build_object('id',w.id,'lane',w.lane,'attempts',w.attempts,'error',w.error,'nextAt',w.next_at) ORDER BY w.lane)
            FROM clickman_worker_jobs w WHERE w.kind='lane' AND w.attempts>0 AND w.project_id=$1),'[]')) AS status",vec![p.into()])).await?.expect("aggregate");
        Ok(r.try_get("", "status")?)
    }
    pub async fn retry_segment_batch(&self, p: Uuid, id: Uuid) -> Result<bool> {
        let tx = self.connection().begin().await?;
        let r=tx.execute_raw(sql("UPDATE clickman_worker_jobs SET attempts=0,error=NULL,next_at=clock_timestamp() WHERE kind='lane' AND attempts>0 AND project_id=$1 AND id=$2",vec![p.into(),id.into()])).await?;
        tx.commit().await?;
        Ok(r.rows_affected() == 1)
    }
}
