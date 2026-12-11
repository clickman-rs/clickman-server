//! Durable segment processing. Every checkpoint is committed with its effects; a
//! worker can be stopped between any two pages, including during archive import.
pub(crate) mod archive;
mod batch;
mod dense;
mod evaluate;
pub use batch::SegmentBatch;
mod refresh;
mod rollout;
mod schedule;
mod simple;
pub use schedule::WorkKind;

use crate::{Error, Result, Storage, sql};
use chrono::{DateTime, Utc};
pub use refresh::AnalyticsRefresh;
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerLane {
    Live(i32),
    Build,
}

impl WorkerLane {
    pub fn key(self) -> String {
        match self {
            Self::Live(shard) => format!("live-{shard}"),
            Self::Build => "build".into(),
        }
    }
}

impl Storage {
    /// One independently retryable page. The advisory lock is private to a worker
    /// shard; ingestion, the direct campaign queue and other projects never take it.
    pub async fn segment_page(
        &self,
        p: Uuid,
        lane: WorkerLane,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        self.segment_page_inner(p, lane, None, now).await
    }
    async fn segment_page_inner(
        &self,
        p: Uuid,
        lane: WorkerLane,
        batch: Option<SegmentBatch>,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let tx = self.connection().begin().await?;
        if let Some(b) = batch
            && tx
                .execute_raw(sql(
                    "DELETE FROM clickman_worker_jobs WHERE id=$1 AND lease=$2",
                    vec![b.id.into(), b.lease.into()],
                ))
                .await?
                .rows_affected()
                == 0
        {
            return Ok(false);
        }

        tx.execute_unprepared("SET LOCAL statement_timeout='5s'")
            .await?;
        let key = lane.key();
        let number = match lane {
            WorkerLane::Live(shard) => 941 + i64::from(shard),
            WorkerLane::Build => 950,
        };
        if !tx
            .query_one_raw(sql(
                "SELECT pg_try_advisory_xact_lock(hashtextextended($1::uuid::text,$2)) AS got",
                vec![p.into(), number.into()],
            ))
            .await?
            .expect("advisory lock")
            .try_get::<bool>("", "got")?
        {
            return Ok(false);
        }
        // Concurrent publications hold a compatible share lock. Switching modes waits
        // for already-running pages, so there can be only one publisher at cutover.
        tx.execute_raw(sql(
            "SELECT pg_advisory_xact_lock_shared(hashtextextended($1::uuid::text,955))",
            vec![p.into()],
        ))
        .await?;
        let mode = mode(&tx, p).await?;
        if mode == "legacy" {
            return Ok(false);
        }
        if tx.query_one_raw(sql("SELECT 1 FROM clickman_worker_jobs WHERE project_id=$1 AND lane=$2 AND attempts>0 AND (next_at IS NULL OR next_at>$3)",vec![p.into(),key.clone().into(),now.into()])).await?.is_some(){return Ok(false);}
        let progress = match lane {
            WorkerLane::Live(shard) => live(&tx, p, shard, now).await?,
            WorkerLane::Build => {
                let seeded = archive::seed_source(self, &tx, p, now).await?;
                let built = build(&tx, p, now).await?;
                seeded || built
            }
        };
        let published = if mode == "live" {
            evaluate::publish(&tx, p).await?
        } else {
            0
        };
        tx.commit().await?;
        Ok(progress || published > 0)
    }
    pub async fn segment_mode(&self, p: Uuid) -> Result<String> {
        let row=self.connection().query_one_raw(sql("SELECT COALESCE(settings->>'segment_mode','live') AS mode FROM clickman_projects WHERE id=$1",vec![p.into()])).await?.expect("mode");
        Ok(row.try_get("", "mode")?)
    }
}

async fn mode(tx: &DatabaseTransaction, p: Uuid) -> Result<String> {
    // A row exists from project creation or migration. Older externally seeded
    // projects can also initialize lazily.
    let row = tx
        .query_one_raw(sql(
            "SELECT COALESCE(settings->>'segment_mode','live') AS mode FROM clickman_projects WHERE id=$1 FOR SHARE",
            vec![p.into()],
        ))
        .await?;
    Ok(row
        .map(|r| r.try_get("", "mode"))
        .transpose()?
        .unwrap_or_else(|| "live".into()))
}

async fn live(tx: &DatabaseTransaction, p: Uuid, shard: i32, now: DateTime<Utc>) -> Result<bool> {
    let facts=tx.query_all_raw(sql("SELECT seq,actor_id,confirmed,event,occurred_at,fields FROM clickman_segment_facts WHERE project_id=$1 AND actor_id % 4=$2 AND pending ORDER BY seq LIMIT 128",vec![p.into(),i64::from(shard).into()])).await?;
    let timers=tx.query_all_raw(sql("SELECT a.segment_id,a.actor_id FROM clickman_segment_members a JOIN clickman_segments s ON a.candidate AND s.id=a.segment_id AND s.revision=a.revision AND s.enabled WHERE a.project_id=$1 AND a.actor_id % 4=$2 AND a.due_at<=$3 ORDER BY a.due_at LIMIT 64",vec![p.into(),i64::from(shard).into(),now.into()])).await?;
    if facts.is_empty() && timers.is_empty() {
        return Ok(false);
    }
    let mut targets: BTreeMap<Uuid, BTreeSet<i64>> = BTreeMap::new();
    let mut seqs = Vec::new();
    let mut changes: BTreeMap<i64, Vec<(bool, clickman_analytics::Occurrence)>> = BTreeMap::new();
    if !facts.is_empty() {
        let mut affected = Vec::with_capacity(facts.len());
        let mut trusted_names = BTreeSet::new();
        let mut public_names = BTreeSet::new();
        for r in facts {
            seqs.push(r.try_get::<i64>("", "seq")?);
            let actor: i64 = r.try_get("", "actor_id")?;
            let confirmed: bool = r.try_get("", "confirmed")?;
            let event: String = r.try_get("", "event")?;
            if confirmed {
                trusted_names.insert(event.clone());
            } else {
                public_names.insert(event.clone());
            }
            let fields: Value = r.try_get("", "fields")?;
            affected
                .push(json!({"actor":actor,"confirmed":confirmed,"event":event,"fields":fields}));
            changes.entry(actor).or_default().push((
                confirmed,
                clickman_analytics::Occurrence {
                    actor,
                    event,
                    at: r
                        .try_get::<DateTime<Utc>>("", "occurred_at")?
                        .timestamp_millis(),
                    fields: serde_json::from_value(fields)
                        .map_err(|e| Error::Invalid(e.to_string()))?,
                },
            ));
        }
        let rows=tx.query_all_raw(sql("SELECT DISTINCT d.segment_id,n.actor FROM jsonb_to_recordset($2) n(actor bigint,confirmed boolean,event text,fields jsonb) JOIN clickman_segment_dependencies d ON d.project_id=$1 AND d.confirmed=n.confirmed AND d.event=n.event AND clickman_matches_steps(n.fields,d.predicates) WHERE (d.confirmed AND d.event=ANY($3)) OR (NOT d.confirmed AND d.event=ANY($4))",vec![p.into(),json!(affected).into(),Vec::from_iter(trusted_names).into(),Vec::from_iter(public_names).into()])).await?;
        for r in rows {
            targets
                .entry(r.try_get("", "segment_id")?)
                .or_default()
                .insert(r.try_get("", "actor")?);
        }
    }
    for r in timers {
        targets
            .entry(r.try_get("", "segment_id")?)
            .or_default()
            .insert(r.try_get("", "actor_id")?);
    }
    evaluate::apply(tx, p, targets, Some(&changes), now).await?;
    if !seqs.is_empty() {
        tx.execute_raw(sql("UPDATE clickman_segment_facts SET pending=false WHERE project_id=$1 AND actor_id % 4=$2 AND pending AND seq=ANY($3)",vec![p.into(),i64::from(shard).into(),seqs.into()])).await?;
    }
    Ok(true)
}

async fn build(tx: &DatabaseTransaction, p: Uuid, now: DateTime<Utc>) -> Result<bool> {
    let Some(job)=tx.query_one_raw(sql("SELECT b.segment_id,s.revision,COALESCE((b.data->>'actor_cursor')::bigint,0) AS actor_cursor FROM clickman_worker_jobs b JOIN clickman_segments s ON s.id=b.segment_id AND s.revision=(b.data->>'revision')::int WHERE b.kind='build' AND b.project_id=$1 AND NOT EXISTS(
       SELECT FROM clickman_segment_dependencies d JOIN clickman_segment_sources src USING(project_id,confirmed,event) WHERE d.segment_id=b.segment_id AND src.phase<>'ready')
       ORDER BY actor_cursor,b.segment_id LIMIT 1 FOR NO KEY UPDATE OF s SKIP LOCKED",vec![p.into()])).await? else{return Ok(false)};
    let id: Uuid = job.try_get("", "segment_id")?;
    let rev: i32 = job.try_get("", "revision")?;
    let cursor: i64 = job.try_get("", "actor_cursor")?;
    let ids:BTreeSet<i64>=tx.query_all_raw(sql("SELECT id FROM clickman_actors WHERE project_id=$1 AND id>$2 AND merged_into_id IS NULL AND external_id<>'*' ORDER BY id LIMIT 128",vec![p.into(),cursor.into()])).await?.into_iter().map(|r|Ok(r.try_get("","id")?)).collect::<Result<_>>()?;
    let complete = ids.len() < 128;
    let end = ids.last().copied().unwrap_or(cursor);
    if !ids.is_empty() {
        evaluate::apply(tx, p, BTreeMap::from([(id, ids)]), None, now).await?;
    }
    if complete {
        tx.execute_raw(sql("UPDATE clickman_segments SET ready_revision=$3,evaluated_at=$4 WHERE project_id=$1 AND id=$2 AND revision=$3",vec![p.into(),id.into(),rev.into(),now.into()])).await?;
        tx.execute_raw(sql("DELETE FROM clickman_worker_jobs WHERE kind='build' AND project_id=$1 AND segment_id=$2 AND (data->>'revision')::int=$3",vec![p.into(),id.into(),rev.into()])).await?;
    } else {
        tx.execute_raw(sql("UPDATE clickman_worker_jobs SET data=jsonb_set(data,'{actor_cursor}',to_jsonb($3::bigint)) WHERE kind='build' AND project_id=$1 AND segment_id=$2",vec![p.into(),id.into(),end.into()])).await?;
    }
    Ok(true)
}

impl crate::MetadataStore {
    /// Reclaim completed history in small commits. Outstanding transitions, facts
    /// and expired timers keep the replay horizon alive across a worker outage.
    pub(crate) async fn prune_segment_index(&self, p: Uuid, now: DateTime<Utc>) -> Result<()> {
        let tx = self.connection().begin().await?;
        tx.execute_unprepared("SET LOCAL statement_timeout='5s'")
            .await?;
        tx.execute_raw(sql("WITH obsolete AS (
          SELECT st.ctid FROM clickman_segment_members st JOIN clickman_segments s ON s.id=st.segment_id
          WHERE st.project_id=$1 AND ((st.candidate AND NOT s.enabled) OR (st.revision<>s.revision AND st.revision IS DISTINCT FROM s.ready_revision)) LIMIT 512)
          DELETE FROM clickman_segment_members st USING obsolete o WHERE st.ctid=o.ctid",vec![p.into()])).await?;
        tx.execute_raw(sql("WITH obsolete AS (
            SELECT e.id FROM clickman_segment_entries e JOIN clickman_segments s ON s.id=e.segment_id
            WHERE e.project_id=$1 AND NOT e.published AND (NOT s.enabled OR e.revision<>s.revision) LIMIT 512)
            DELETE FROM clickman_segment_entries e USING obsolete o WHERE e.id=o.id",vec![p.into()])).await?;
        tx.execute_raw(sql("WITH horizon AS (SELECT LEAST($2::timestamptz,
          (SELECT min(accepted_at) FROM clickman_segment_facts WHERE project_id=$1 AND pending),
          (SELECT min(due_at) FROM clickman_segment_members WHERE candidate AND project_id=$1 AND due_at<=$2)) AS at),
          cutoff AS (SELECT GREATEST(at-interval '366 days',
            date_trunc('month', $2::timestamptz-((settings->>'retention_days')::int*interval '1 day'),'UTC')) AS at FROM horizon,clickman_projects WHERE id=$1),
          expired AS (SELECT f.ctid FROM clickman_segment_facts f,cutoff WHERE f.project_id=$1 AND NOT f.pending AND f.occurred_at<cutoff.at ORDER BY f.occurred_at LIMIT 2048)
          DELETE FROM clickman_segment_facts f USING expired e WHERE f.ctid=e.ctid",vec![p.into(),now.into()])).await?;
        tx.execute_raw(sql("DELETE FROM clickman_worker_jobs WHERE id IN(SELECT id FROM clickman_worker_jobs WHERE kind='refresh' AND project_id=$1 AND status IN ('completed','failed') AND created_at<$2-interval '30 days' LIMIT 128)",vec![p.into(),now.into()])).await?;
        tx.commit().await?;
        Ok(())
    }
}
