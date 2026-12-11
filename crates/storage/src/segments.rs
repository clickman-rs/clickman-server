use crate::{Error, MetadataStore, ObservationQuery, Result, Storage, lock_project, sql};
use chrono::{DateTime, Utc};
use clickman_analytics::{Funnel, Occurrence, Segment, SegmentRule};
use sea_orm::{ConnectionTrait, DatabaseTransaction, QueryResult, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedSegment {
    pub id: Uuid,
    pub definition: Segment,
    pub enabled: bool,
    pub fire_existing: bool,
    pub revision: i32,
    pub updated_at: DateTime<Utc>,
    pub evaluated_at: Option<DateTime<Utc>>,
    pub members: i64,
}
fn row(r: QueryResult) -> Result<SavedSegment> {
    Ok(SavedSegment {
        id: r.try_get("", "id")?,
        definition: serde_json::from_value(r.try_get("", "definition")?)
            .map_err(|e| Error::Invalid(e.to_string()))?,
        enabled: r.try_get("", "enabled")?,
        fire_existing: r.try_get("", "fire_existing")?,
        revision: r.try_get("", "revision")?,
        updated_at: r.try_get("", "updated_at")?,
        evaluated_at: r.try_get("", "evaluated_at")?,
        members: r.try_get("", "members")?,
    })
}
const SEGMENTS:&str="SELECT s.id,s.definition,s.enabled,s.fire_existing,s.revision,s.updated_at,
        GREATEST(s.evaluated_at,(SELECT st.evaluated_at FROM clickman_segment_members st WHERE st.candidate AND st.project_id=s.project_id AND st.segment_id=s.id AND st.revision=s.ready_revision ORDER BY st.evaluated_at DESC LIMIT 1)) AS evaluated_at, CASE WHEN NOT s.enabled THEN 0 WHEN s.ready_revision IS NOT NULL AND COALESCE((SELECT settings->>'segment_mode' FROM clickman_projects WHERE id=s.project_id),'live')='live' THEN (SELECT count(*) FROM clickman_segment_members st WHERE st.candidate AND st.project_id=s.project_id AND st.segment_id=s.id AND st.revision=s.ready_revision AND st.present) ELSE (SELECT count(*) FROM clickman_segment_members m WHERE NOT m.candidate AND m.project_id=s.project_id AND m.segment_id=s.id AND m.revision=s.revision AND m.present) END AS members FROM clickman_segments s WHERE s.project_id=$1";
impl MetadataStore {
    pub async fn segments(&self, project: Uuid) -> Result<Vec<SavedSegment>> {
        self.db
            .query_all_raw(sql(
                &format!("{SEGMENTS} ORDER BY s.key"),
                vec![project.into()],
            ))
            .await?
            .into_iter()
            .map(row)
            .collect()
    }
    async fn saved_segment(&self, project: Uuid, id: Uuid) -> Result<SavedSegment> {
        row(self
            .db
            .query_one_raw(sql(
                &format!("{SEGMENTS} AND s.id=$2"),
                vec![project.into(), id.into()],
            ))
            .await?
            .ok_or_else(|| Error::Invalid("segment not found".into()))?)
    }
    pub async fn save_segment(
        &self,
        project: Uuid,
        value: Value,
        enabled: bool,
        fire_existing: bool,
    ) -> Result<SavedSegment> {
        self.write_segment(project, value, enabled, fire_existing, false)
            .await
    }

    /// Initialize a host default once without overwriting an operator's definition.
    pub async fn ensure_segment(
        &self,
        project: Uuid,
        value: Value,
        enabled: bool,
        fire_existing: bool,
    ) -> Result<SavedSegment> {
        self.write_segment(project, value, enabled, fire_existing, true)
            .await
    }
    async fn write_segment(
        &self,
        project: Uuid,
        value: Value,
        enabled: bool,
        fire_existing: bool,
        seed: bool,
    ) -> Result<SavedSegment> {
        let tx = Arc::new(self.db.begin().await?);
        lock_project(tx.as_ref(), project).await?;
        let scoped = MetadataStore::from_transaction(tx.clone())?;
        let segment =
            Segment::parse(value, &scoped.funnels(project).await?).map_err(Error::Invalid)?;
        let definition = serde_json::to_value(&segment).expect("segment definition");
        let current=tx.query_one_raw(sql("SELECT id,definition,enabled FROM clickman_segments WHERE project_id=$1 AND key=$2",vec![project.into(),segment.key.clone().into()])).await?;
        let mut reset = true;
        let id = if let Some(current) = current {
            if seed {
                let id: Uuid = current.try_get("", "id")?;
                let saved = scoped.saved_segment(project, id).await?;
                drop(scoped);
                Arc::try_unwrap(tx)
                    .map_err(|_| Error::Invalid("segment transaction remained in use".into()))?
                    .commit()
                    .await?;
                return Ok(saved);
            }
            reset = current.try_get::<Value>("", "definition")?["rule"] != definition["rule"]
                || current.try_get::<bool>("", "enabled")? != enabled;
            let id: Uuid = current.try_get("", "id")?;
            tx.execute_raw(sql("UPDATE clickman_segments SET definition=$3,enabled=$4,fire_existing=$5,revision=revision+CASE WHEN $6 THEN 1 ELSE 0 END,updated_at=CASE WHEN $6 THEN now() ELSE updated_at END,evaluated_at=CASE WHEN $6 THEN NULL ELSE evaluated_at END WHERE project_id=$1 AND id=$2",vec![project.into(),id.into(),definition.into(),enabled.into(),fire_existing.into(),reset.into()])).await?;
            id
        } else {
            let id = Uuid::now_v7();
            tx.execute_raw(sql("INSERT INTO clickman_segments(id,project_id,key,definition,enabled,fire_existing) VALUES($1,$2,$3,$4,$5,$6)",vec![id.into(),project.into(),segment.key.into(),definition.into(),enabled.into(),fire_existing.into()])).await?;
            id
        };
        if reset {
            compile_dependencies(&tx, project, id).await?;
            tx.execute_raw(sql("UPDATE clickman_webhook_deliveries d SET status='canceled' FROM clickman_webhooks w WHERE d.project_id=$1 AND d.webhook_id=w.id AND w.segment_id=$2 AND d.status='pending'",vec![project.into(),id.into()])).await?;
        }
        let result = scoped.saved_segment(project, id).await?;
        drop(scoped);
        Arc::try_unwrap(tx)
            .map_err(|_| Error::Invalid("segment transaction remained in use".into()))?
            .commit()
            .await?;
        Ok(result)
    }
    pub async fn delete_segment(&self, project: Uuid, id: Uuid) -> Result<bool> {
        let tx = self.db.begin().await?;
        lock_project(&tx, project).await?;
        let count = tx
            .execute_raw(sql(
                "DELETE FROM clickman_segments WHERE project_id=$1 AND id=$2",
                vec![project.into(), id.into()],
            ))
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(count > 0)
    }
}

/// Compile routing edges when a definition changes, in the same transaction as the rule.
pub(crate) async fn compile_dependencies(
    tx: &DatabaseTransaction,
    project: Uuid,
    id: Uuid,
) -> Result<()> {
    let row=tx.query_one_raw(sql("SELECT definition,enabled,revision,updated_at FROM clickman_segments WHERE project_id=$1 AND id=$2",
        vec![project.into(),id.into()])).await?.ok_or_else(||Error::Invalid("segment not found".into()))?;
    let rev: i32 = row.try_get("", "revision")?;
    let funnels = crate::management::load_funnels(tx, project).await?;
    let segment =
        Segment::parse(row.try_get("", "definition")?, &funnels).map_err(Error::Invalid)?;
    let confirmed = segment.uses_confirmed_events();
    let mut routes: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
    let enabled = row.try_get::<bool>("", "enabled")?;
    if enabled {
        let steps: Vec<_> = match &segment.rule {
            SegmentRule::Event { filter, .. } => vec![filter],
            SegmentRule::InactiveAfter { entry, absent, .. } => vec![entry, absent],
            SegmentRule::Funnel { funnel_key, .. } => funnels
                .iter()
                .find(|f| &f.key == funnel_key)
                .ok_or_else(|| Error::Invalid("unknown funnel".into()))?
                .steps
                .iter()
                .collect(),
        };
        for step in steps {
            for event in step.events() {
                routes.entry(event).or_default().push(json!(step.filters));
            }
        }
    }
    let names: Vec<String> = routes.keys().map(|s| s.to_string()).collect();
    tx.execute_raw(sql("DELETE FROM clickman_segment_dependencies WHERE project_id=$1 AND segment_id=$2 AND (confirmed<>$3 OR NOT(event=ANY($4)))",
        vec![project.into(),id.into(),confirmed.into(),names.into()])).await?;
    tx.execute_raw(sql(
        "DELETE FROM clickman_worker_jobs WHERE project_id=$1 AND segment_id=$2",
        vec![project.into(), id.into()],
    ))
    .await?;
    if enabled {
        let from = segment.from(&funnels, row.try_get("", "updated_at")?)
            - chrono::TimeDelta::milliseconds(1);
        for (name, predicates) in routes {
            tx.execute_raw(sql("INSERT INTO clickman_segment_dependencies(project_id,segment_id,revision,confirmed,event,predicates)
                VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(project_id,confirmed,event,segment_id) DO UPDATE SET predicates=excluded.predicates,revision=excluded.revision",
                vec![project.into(),id.into(),rev.into(),confirmed.into(),name.into(),json!(predicates).into()])).await?;
            tx.execute_raw(sql("INSERT INTO clickman_segment_sources(project_id,confirmed,event,coverage_from) VALUES($1,$2,$3,$4)
                ON CONFLICT(project_id,confirmed,event) DO UPDATE SET phase='raw',cursor_id=NULL,coverage_from=excluded.coverage_from
                WHERE clickman_segment_sources.phase='dormant' OR excluded.coverage_from<clickman_segment_sources.coverage_from",
                vec![project.into(),confirmed.into(),name.into(),from.into()])).await?;
        }
        tx.execute_raw(sql("INSERT INTO clickman_worker_jobs(project_id,segment_id,kind,data) VALUES($1,$2,'build',jsonb_build_object('revision',$3::int))",
            vec![project.into(),id.into(),rev.into()])).await?;
    }
    Ok(())
}

// Confirmed receipts use a dedicated origin in the event journal. Segment membership
// uses the same actor IDs and entry/exit logic, including accounts with analytics off.
async fn confirmed_observations(
    tx: &DatabaseTransaction,
    project: Uuid,
    triggers: &BTreeSet<String>,
    from: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Vec<Occurrence>> {
    if triggers.is_empty() {
        return Ok(Vec::new());
    }
    let args = vec![
        project.into(),
        json!(triggers).into(),
        from.into(),
        now.into(),
    ];
    tx.execute_raw(sql("INSERT INTO clickman_actors(project_id,external_id,first_seen_on,has_events)
      SELECT project_id,external_id,(min(occurred_at) AT TIME ZONE 'UTC')::date,false FROM clickman_events
      WHERE project_id=$1 AND origin='host' AND 'host:'||event IN (SELECT jsonb_array_elements_text($2)) AND occurred_at BETWEEN $3 AND $4
      GROUP BY project_id,external_id ON CONFLICT(project_id,external_id) DO NOTHING",args.clone())).await?;
    tx.query_all_raw(sql("SELECT a.id AS actor,e.event,e.occurred_at FROM clickman_events e
      JOIN clickman_actors a ON a.project_id=e.project_id AND a.external_id=e.external_id
      WHERE e.project_id=$1 AND e.origin='host' AND 'host:'||e.event IN (SELECT jsonb_array_elements_text($2)) AND e.occurred_at BETWEEN $3 AND $4",args)).await?
      .into_iter().map(|row|Ok(Occurrence {actor:row.try_get("","actor")?,event:row.try_get("","event")?,
        at:row.try_get::<DateTime<Utc>>("","occurred_at")?.timestamp_millis(),fields:BTreeMap::new()})).collect()
}

fn fields(segment: &Segment, funnels: &[Funnel]) -> BTreeSet<String> {
    match &segment.rule {
        SegmentRule::Event { filter, .. } => filter.filters.keys().cloned().collect(),
        SegmentRule::InactiveAfter { entry, absent, .. } => entry
            .filters
            .keys()
            .chain(absent.filters.keys())
            .cloned()
            .collect(),
        SegmentRule::Funnel { funnel_key, .. } => funnels
            .iter()
            .find(|f| f.key == *funnel_key)
            .expect("validated funnel")
            .steps
            .iter()
            .flat_map(|s| s.filters.keys().cloned())
            .collect(),
    }
}
impl Storage {
    /// Run an explicit synchronous evaluation using the configured publisher.
    pub async fn evaluate_segments(&self, project: Uuid, now: DateTime<Utc>) -> Result<u64> {
        if self.segment_mode(project).await? != "live" {
            return self.evaluate_segments_reference(project, now).await;
        }
        let count = || async {
            Ok::<i64, Error>(
                self.connection()
                    .query_one_raw(sql(
                        "SELECT count(*) AS n FROM clickman_segment_entries WHERE published AND project_id=$1",
                        vec![project.into()],
                    ))
                    .await?
                    .expect("aggregate")
                    .try_get("", "n")?,
            )
        };
        let before = count().await?;
        loop {
            let mut progress = self
                .segment_page(project, crate::WorkerLane::Build, now)
                .await?;
            for shard in 0..4 {
                progress |= self
                    .segment_page(project, crate::WorkerLane::Live(shard), now)
                    .await?;
            }
            if !progress {
                break;
            }
        }
        Ok((count().await? - before).max(0) as u64)
    }
    pub(crate) async fn evaluate_segments_reference(
        &self,
        project: Uuid,
        now: DateTime<Utc>,
    ) -> Result<u64> {
        let tx = Arc::new(self.connection().begin().await?);
        // Only the legacy publication lane is serialized; ingestion remains available.
        tx.execute_raw(sql(
            "SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text,954))",
            vec![project.into()],
        ))
        .await?;
        let mode = tx
            .query_one_raw(sql(
                "SELECT COALESCE(settings->>'segment_mode','live') AS mode FROM clickman_projects WHERE id=$1 FOR SHARE",
                vec![project.into()],
            ))
            .await?;
        if mode.is_none_or(|r| r.try_get::<String>("", "mode").is_ok_and(|m| m == "live")) {
            return Ok(0);
        }
        let scoped = self.in_transaction(tx.clone())?;
        let segments: Vec<_> = scoped
            .segments(project)
            .await?
            .into_iter()
            .filter(|s| s.enabled)
            .collect();
        if segments.is_empty() {
            return Ok(0);
        }
        let funnels = scoped.funnels(project).await?;
        let mut from = now;
        let mut events = BTreeSet::new();
        let mut keys = BTreeSet::new();
        let mut confirmed = BTreeSet::new();
        for s in &segments {
            s.definition.validate(&funnels).map_err(Error::Invalid)?;
            from = from.min(s.definition.from(&funnels, now));
            if s.definition.uses_confirmed_events() {
                confirmed.extend(
                    s.definition
                        .event_names(&funnels)
                        .into_iter()
                        .map(|name| format!("host:{name}")),
                );
                continue;
            }
            events.extend(s.definition.event_names(&funnels));
            keys.extend(fields(&s.definition, &funnels));
        }
        let receipts = confirmed_observations(tx.as_ref(), project, &confirmed, from, now).await?;
        let observations = if events.is_empty() {
            Vec::new()
        } else {
            self.adapter
                .observations(
                    &scoped.metadata,
                    project,
                    &ObservationQuery {
                        from,
                        to: now,
                        events: events.into_iter().collect(),
                        fields: keys,
                    },
                )
                .await?
        };
        let mut entries = 0;
        for s in segments {
            let source = if s.definition.uses_confirmed_events() {
                &receipts
            } else {
                &observations
            };
            let candidates = s.definition.members(source, &funnels, now);
            let previous=tx.query_all_raw(sql("SELECT actor_id,present,entries,revision FROM clickman_segment_members WHERE NOT candidate AND project_id=$1 AND segment_id=$2 AND revision=$3",vec![project.into(),s.id.into(),s.revision.into()])).await?;
            let mut states: BTreeMap<i64, (bool, i32, i32)> = BTreeMap::new();
            for row in previous {
                states.insert(
                    row.try_get("", "actor_id")?,
                    (
                        row.try_get("", "present")?,
                        row.try_get("", "entries")?,
                        row.try_get("", "revision")?,
                    ),
                );
            }
            for (actor, (present, _, revision)) in &states {
                if *present && (*revision != s.revision || !candidates.contains_key(actor)) {
                    tx.execute_raw(sql("UPDATE clickman_segment_members SET present=false,evaluated_at=$4 WHERE NOT candidate AND project_id=$1 AND segment_id=$2 AND actor_id=$3 AND revision=$5",vec![project.into(),s.id.into(),(*actor).into(),now.into(),s.revision.into()])).await?;
                }
            }
            for (actor, qualified) in candidates {
                let previous = states.get(&actor);
                if previous
                    .is_some_and(|(present, _, revision)| *present && *revision == s.revision)
                {
                    continue;
                }
                let ordinal = previous
                    .filter(|(_, _, revision)| *revision == s.revision)
                    .map(|(_, count, _)| count + 1)
                    .unwrap_or(1);
                tx.execute_raw(sql("INSERT INTO clickman_segment_members(project_id,segment_id,actor_id,present,entries,revision,entered_at,evaluated_at) VALUES($1,$2,$3,true,$4,$5,$6,$6) ON CONFLICT(project_id,segment_id,revision,actor_id,candidate) DO UPDATE SET present=true,entries=$4,revision=$5,entered_at=$6,evaluated_at=$6",vec![project.into(),s.id.into(),actor.into(),ordinal.into(),s.revision.into(),now.into()])).await?;
                // Suppress historical matches when a segment is first created
                // or its rule changes, unless backfill was explicitly enabled.
                if ordinal == 1 && !s.fire_existing && qualified < s.updated_at.timestamp_millis() {
                    continue;
                }
                let external:String=tx.query_one_raw(sql("SELECT external_id FROM clickman_actors WHERE project_id=$1 AND id=$2 AND erased_at IS NULL",vec![project.into(),actor.into()])).await?.expect("active segment actor").try_get("","external_id")?;
                let id = Uuid::now_v7();
                let payload = json!({"id":id,"type":"segment.entered","projectId":project,"segment":{"id":s.id,"key":s.definition.key,"name":s.definition.name,"revision":s.revision},"externalId":external,"enteredAt":now,"qualifiedAt":DateTime::from_timestamp_millis(qualified),"ordinal":ordinal});
                let entry = tx.query_one_raw(sql("INSERT INTO clickman_segment_entries(id,project_id,segment_id,actor_id,ordinal,revision,payload,created_at)
                    VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(project_id,segment_id,actor_id,revision,ordinal) DO UPDATE
                    SET published=true,payload=excluded.payload || jsonb_build_object('id',clickman_segment_entries.id)
                    WHERE NOT clickman_segment_entries.published RETURNING id",
                    vec![id.into(),project.into(),s.id.into(),actor.into(),ordinal.into(),s.revision.into(),payload.into(),now.into()])).await?;
                let Some(entry) = entry else { continue };
                let id: Uuid = entry.try_get("", "id")?;
                tx.execute_raw(sql("INSERT INTO clickman_webhook_deliveries(id,project_id,webhook_id,entry_id,next_attempt_at) SELECT gen_random_uuid(),$1,w.id,$2,$4 FROM clickman_webhooks w WHERE w.project_id=$1 AND w.segment_id=$3 AND w.enabled ON CONFLICT DO NOTHING",vec![project.into(),id.into(),s.id.into(),now.into()])).await?;
                entries += 1;
            }
            tx.execute_raw(sql(
                "UPDATE clickman_segments SET evaluated_at=$3 WHERE project_id=$1 AND id=$2",
                vec![project.into(), s.id.into(), now.into()],
            ))
            .await?;
        }
        drop(scoped);
        Arc::try_unwrap(tx)
            .map_err(|_| Error::Invalid("segment evaluation transaction remained in use".into()))?
            .commit()
            .await?;
        Ok(entries)
    }
}
