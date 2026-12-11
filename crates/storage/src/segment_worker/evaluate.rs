use super::*;
use clickman_analytics::{Funnel, Occurrence, Segment};

#[derive(Debug)]
struct State {
    present: bool,
    entries: i32,
    evaluated: DateTime<Utc>,
    due: Option<DateTime<Utc>>,
}

fn instant(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).expect("stored time")
}

/// The identity-change barrier held by segment_page fences merge/erase. Serialize
/// worker updates to the same canonical actor without locking the analytics actor
/// rows, which are also written by ingestion and archive rotation.
async fn canonical(tx: &DatabaseTransaction, p: Uuid, ids: Vec<i64>) -> Result<BTreeMap<i64, i64>> {
    let rows=tx.query_all_raw(sql(
        "SELECT original.id, c.id AS canonical FROM clickman_actors original
         JOIN clickman_actors c ON c.project_id=original.project_id AND c.id=COALESCE(original.merged_into_id,original.id)
         WHERE original.project_id=$1 AND original.id=ANY($2) AND original.erased_at IS NULL AND c.external_id<>'*'",
        vec![p.into(),ids.into()],
    )).await?;
    let aliases: BTreeMap<i64, i64> = rows
        .into_iter()
        .map(|r| Ok((r.try_get("", "id")?, r.try_get("", "canonical")?)))
        .collect::<Result<_>>()?;
    let keys: BTreeSet<i64> = aliases.values().copied().collect();
    let locked=tx.query_one_raw(sql("SELECT COALESCE(bool_and(pg_try_advisory_xact_lock(hashtextextended('clickman-segment-actor/'||actor::text,0))),true) AS all_locked FROM (SELECT actor FROM unnest($1::bigint[]) actor ORDER BY actor) ordered",vec![keys.into_iter().collect::<Vec<_>>().into()])).await?.expect("aggregate");
    if !locked.try_get::<bool>("", "all_locked")? {
        return Err(Error::WorkerBusy);
    }
    Ok(aliases)
}

type Changes = BTreeMap<i64, Vec<(bool, Occurrence)>>;
pub(super) async fn apply(
    tx: &DatabaseTransaction,
    p: Uuid,
    segments: BTreeMap<Uuid, BTreeSet<i64>>,
    changed: Option<&Changes>,
    now: DateTime<Utc>,
) -> Result<()> {
    if segments.is_empty() {
        return Ok(());
    }
    // Definition edits lock the segment first and then invalidate its cursor.
    // Live workers take every definition lock before they lock any shared actor.
    let definitions: Vec<_> = segments.keys().copied().collect();
    tx.query_all_raw(sql(
        "SELECT id FROM clickman_segments WHERE project_id=$1 AND id=ANY($2) ORDER BY id FOR SHARE",
        vec![p.into(), definitions.into()],
    ))
    .await?;
    let all: BTreeSet<i64> = segments.values().flatten().copied().collect();
    let aliases = canonical(tx, p, all.into_iter().collect()).await?;
    let funnels = crate::management::load_funnels(tx, p).await?;
    for (id, actors) in segments {
        let Some(row)=tx.query_one_raw(sql("SELECT s.definition,s.updated_at,s.fire_existing,s.revision FROM clickman_segments s WHERE project_id=$1 AND id=$2 AND enabled AND (s.ready_revision=s.revision OR NOT EXISTS(SELECT FROM clickman_segment_dependencies d JOIN clickman_segment_sources src USING(project_id,confirmed,event) WHERE d.segment_id=s.id AND src.phase<>'ready')) FOR SHARE OF s",vec![p.into(),id.into()])).await? else{continue};
        let rule: Segment = serde_json::from_value(row.try_get("", "definition")?)
            .map_err(|e| Error::Invalid(e.to_string()))?;
        let updated: DateTime<Utc> = row.try_get("", "updated_at")?;
        let fire: bool = row.try_get("", "fire_existing")?;
        let rev: i32 = row.try_get("", "revision")?;
        let actors: Vec<_> = actors
            .iter()
            .filter_map(|id| aliases.get(id).copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let previous=tx.query_all_raw(sql("SELECT actor_id,present,entries,evaluated_at,due_at FROM clickman_segment_members WHERE candidate AND project_id=$1 AND segment_id=$2 AND revision=$3 AND actor_id=ANY($4)",vec![p.into(),id.into(),rev.into(),actors.clone().into()])).await?;
        let mut states = BTreeMap::new();
        for r in previous {
            states.insert(
                r.try_get::<i64>("", "actor_id")?,
                State {
                    present: r.try_get("", "present")?,
                    entries: r.try_get("", "entries")?,
                    evaluated: r.try_get("", "evaluated_at")?,
                    due: r.try_get("", "due_at")?,
                },
            );
        }
        // A continuously present event-rule member cannot leave before its timer.
        // Extend that timer using only this accepted batch, even for a very hot user.
        let mut writes = Vec::new();
        let mut inspect = Vec::new();
        for actor in actors {
            if let clickman_analytics::SegmentRule::Event {
                filter, confirmed, ..
            } = &rule.rule
                && let Some(delta) = changed.and_then(|v| v.get(&actor))
                && let Some(st) = states.get(&actor)
                && st.present
                && let Some(mut due) = st.due
                && due > now
            {
                let window = now - rule.from(&funnels, now);
                for (_, o) in delta.iter().filter(|(source, o)| {
                    source == confirmed && o.at <= now.timestamp_millis() && filter.matches(o)
                }) {
                    due = due.max(instant(o.at) + window + chrono::Duration::milliseconds(1));
                }
                writes.push(json!({"actor":actor,"present":true,"entries":st.entries,"due":due}));
            } else {
                inspect.push(actor);
            }
        }
        let actors = inspect;
        let begin = actors
            .iter()
            .map(|a| states.get(a).map_or(updated, |s| s.evaluated))
            .min()
            .unwrap_or(now)
            .min(now);
        let spans = if let clickman_analytics::SegmentRule::Event {
            filter, confirmed, ..
        } = &rule.rule
        {
            let from = rule.from(&funnels, begin);
            let targets: Vec<_> = actors
                .iter()
                .map(|a| {
                    (
                        *a,
                        states
                            .get(a)
                            .map_or(updated, |s| s.evaluated)
                            .min(now)
                            .timestamp_millis(),
                    )
                })
                .collect();
            Some(
                super::simple::intervals(
                    tx,
                    p,
                    &targets,
                    *confirmed,
                    filter,
                    from,
                    (begin - from).num_milliseconds(),
                )
                .await?,
            )
        } else {
            None
        };
        let (histories, dense) = if spans.is_some() {
            (BTreeMap::new(), BTreeSet::new())
        } else {
            history(tx, p, &actors, &rule, &funnels, begin).await?
        };
        let mut transitions = Vec::new();
        for actor in actors {
            let prior = states.remove(&actor);
            let present_before = prior.as_ref().is_some_and(|s| s.present);
            let mut present = present_before;
            let mut entries = prior.as_ref().map_or(0, |s| s.entries);
            let start = prior.as_ref().map_or(updated, |s| s.evaluated).min(now);
            let (points, next, through) = if let Some(spans) = &spans {
                let page = super::simple::timeline(
                    spans.get(&actor).map(Vec::as_slice).unwrap_or_default(),
                    start.timestamp_millis(),
                    now.timestamp_millis(),
                );
                (page.points, page.due, instant(page.through))
            } else if dense.contains(&actor) {
                let page = super::dense::timeline(
                    tx,
                    p,
                    actor,
                    &rule,
                    &funnels,
                    start.timestamp_millis(),
                    now.timestamp_millis(),
                )
                .await?;
                (page.points, page.due, instant(page.through))
            } else {
                let (points, next) = rule.timeline(
                    histories.get(&actor).map(Vec::as_slice).unwrap_or_default(),
                    &funnels,
                    start.timestamp_millis(),
                    now.timestamp_millis(),
                );
                (points, next, now)
            };
            for (at, qualified) in points {
                if let Some(qualified) = qualified
                    && !present
                {
                    entries += 1;
                    if entries > 1 || fire || qualified >= updated.timestamp_millis() {
                        let entered = if at == now.timestamp_millis() {
                            now
                        } else {
                            instant(at).max(updated.min(now))
                        };
                        transitions.push(json!({"actor":actor,"ordinal":entries,"at":entered,"qualified":instant(qualified)}));
                    }
                }
                present = qualified.is_some();
            }
            if prior.is_some() || entries != 0 || next.is_some() {
                writes.push(json!({"actor":actor,"present":present,"entries":entries,"through":through,"due":next.map(instant)}));
            }
        }
        if !writes.is_empty() {
            tx.execute_raw(sql("INSERT INTO clickman_segment_members(candidate,project_id,segment_id,revision,actor_id,present,entries,evaluated_at,due_at)
              SELECT true,$1,$2,$3,n.actor,n.present,n.entries,COALESCE(n.through,$4),n.due FROM jsonb_to_recordset($5) n(actor bigint,present boolean,entries int,through timestamptz,due timestamptz)
              ON CONFLICT(project_id,segment_id,revision,actor_id,candidate) DO UPDATE SET present=excluded.present,entries=excluded.entries,evaluated_at=excluded.evaluated_at,due_at=excluded.due_at",vec![p.into(),id.into(),rev.into(),now.into(),json!(writes).into()])).await?;
        }
        if !transitions.is_empty() {
            tx.execute_raw(sql("INSERT INTO clickman_segment_entries(published,project_id,segment_id,revision,actor_id,ordinal,created_at,qualified_at,bulk)
                SELECT false,$1,$2,$3,n.actor,n.ordinal,n.at,n.qualified,$5 FROM jsonb_to_recordset($4) n(actor bigint,ordinal int,at timestamptz,qualified timestamptz) ON CONFLICT DO NOTHING",vec![p.into(),id.into(),rev.into(),json!(transitions).into(),changed.is_none().into()])).await?;
        }
        // Updating a shared segment row per event would serialize the live shards.
    }
    Ok(())
}

async fn history(
    tx: &DatabaseTransaction,
    p: Uuid,
    actors: &[i64],
    rule: &Segment,
    funnels: &[Funnel],
    begin: DateTime<Utc>,
) -> Result<(BTreeMap<i64, Vec<Occurrence>>, BTreeSet<i64>)> {
    if actors.is_empty() {
        return Ok((BTreeMap::new(), BTreeSet::new()));
    }
    // The size check and fetch share one SQL snapshot. At most 64 KiB of JSON
    // per sparse actor crosses the connection, including during concurrent intake.
    let query="SELECT c.actor, h.event,h.occurred_at,h.fields,h.dense FROM unnest($2::bigint[]) c(actor)
      CROSS JOIN LATERAL (
        WITH sample AS MATERIALIZED (
          SELECT f.event,f.occurred_at,f.fields FROM (SELECT c.actor AS id UNION ALL SELECT a.id FROM clickman_actors a WHERE a.project_id=$1 AND a.merged_into_id=c.actor AND a.erased_at IS NULL) family
          CROSS JOIN LATERAL (SELECT event,occurred_at,fields FROM clickman_segment_facts WHERE project_id=$1 AND actor_id=family.id AND confirmed=$3 AND event=ANY($4) AND occurred_at>=$5 LIMIT 257) f LIMIT 257
        ), size AS (SELECT count(*)>256 OR COALESCE(sum(octet_length(fields::text)),0)>65536 AS dense FROM sample)
        SELECT s.event,s.occurred_at,s.fields,false AS dense FROM sample s,size WHERE NOT size.dense
        UNION ALL SELECT NULL,NULL,NULL,true FROM size WHERE size.dense
      ) h";
    let args = vec![
        p.into(),
        actors.to_vec().into(),
        rule.uses_confirmed_events().into(),
        rule.event_names(funnels).into(),
        rule.from(funnels, begin).into(),
    ];
    let mut result: BTreeMap<i64, Vec<Occurrence>> = BTreeMap::new();
    let mut dense = BTreeSet::new();
    for r in tx.query_all_raw(sql(query, args)).await? {
        let actor: i64 = r.try_get("", "actor")?;
        if r.try_get::<bool>("", "dense")? {
            dense.insert(actor);
            continue;
        }
        result.entry(actor).or_default().push(Occurrence {
            actor,
            event: r.try_get("", "event")?,
            at: r
                .try_get::<DateTime<Utc>>("", "occurred_at")?
                .timestamp_millis(),
            fields: serde_json::from_value(r.try_get("", "fields")?)
                .map_err(|e| Error::Invalid(e.to_string()))?,
        });
    }
    Ok((result, dense))
}

/// Logical uniqueness is shared with the previous publisher and every downstream delivery.
pub(super) async fn publish(tx: &DatabaseTransaction, p: Uuid) -> Result<u64> {
    let lock = tx
        .query_one_raw(sql(
            "SELECT pg_try_advisory_xact_lock(hashtextextended($1::uuid::text,952)) AS acquired",
            vec![p.into()],
        ))
        .await?
        .expect("publisher lock");
    if !lock.try_get::<bool>("", "acquired")? {
        return Ok(0);
    }
    let rows=tx.query_all_raw(sql("SELECT t.*,a.external_id,s.key,s.definition->>'name' AS name FROM clickman_segment_entries t
        JOIN clickman_segments s ON s.id=t.segment_id AND s.ready_revision=t.revision AND s.revision=t.revision AND s.enabled
        JOIN clickman_actors a ON a.id=t.actor_id AND a.project_id=t.project_id AND a.erased_at IS NULL AND a.merged_into_id IS NULL
        WHERE NOT t.published AND t.project_id=$1 AND NOT EXISTS(SELECT FROM clickman_segment_entries older WHERE NOT older.published AND older.project_id=t.project_id AND older.segment_id=t.segment_id AND older.revision=t.revision AND older.actor_id=t.actor_id AND older.ordinal<t.ordinal)
        ORDER BY t.bulk,t.created_at,t.actor_id,t.ordinal,t.id LIMIT 256 FOR UPDATE OF t SKIP LOCKED",vec![p.into()])).await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let mut data = Vec::new();
    for r in rows {
        let id: Uuid = r.try_get("", "id")?;
        let seg: Uuid = r.try_get("", "segment_id")?;
        let actor: i64 = r.try_get("", "actor_id")?;
        let rev: i32 = r.try_get("", "revision")?;
        let ord: i32 = r.try_get("", "ordinal")?;
        let at: DateTime<Utc> = r.try_get("", "created_at")?;
        let payload = json!({"id":id,"type":"segment.entered","projectId":p,"segment":{"id":seg,"key":r.try_get::<String>("","key")?,"name":r.try_get::<String>("","name")?,"revision":rev},"externalId":r.try_get::<String>("","external_id")?,"enteredAt":at,"qualifiedAt":r.try_get::<DateTime<Utc>>("","qualified_at")?,"ordinal":ord});
        data.push(json!({"id":id,"seg":seg,"actor":actor,"rev":rev,"ordinal":ord,"at":at,"payload":payload}));
    }
    let values = json!(data);
    tx.execute_raw(sql(
        "SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text,731))",
        vec![p.into()],
    ))
    .await?;
    tx.execute_raw(sql("WITH published AS (
       UPDATE clickman_segment_entries e SET published=true,payload=n.payload FROM jsonb_to_recordset($2) n(id uuid,payload jsonb)
       WHERE e.project_id=$1 AND e.id=n.id AND NOT e.published RETURNING e.project_id,e.id,e.segment_id,e.created_at)
       INSERT INTO clickman_webhook_deliveries(id,project_id,webhook_id,entry_id,next_attempt_at) SELECT gen_random_uuid(),p.project_id,w.id,p.id,p.created_at FROM published p JOIN clickman_webhooks w ON w.project_id=p.project_id AND w.segment_id=p.segment_id AND w.enabled ON CONFLICT DO NOTHING",vec![p.into(),values.clone().into()])).await?;
    Ok(data.len() as u64)
}
