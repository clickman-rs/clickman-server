use crate::{Error, ProjectSettings, Result, WriteIdentity, lock_project, sql, utc};
use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use clickman_analytics::{CHUNK_EVENTS, Row, decode, encode, partition};
use clickman_protocol::Event;
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const ROTATION_PAGE: i64 = 1024;

impl super::PostgresContext<'_> {
    pub async fn insert(
        &self,
        identity: &WriteIdentity,
        events: &[Event],
        received_at: DateTime<Utc>,
    ) -> Result<u64> {
        self.insert_events(
            identity.project_id,
            &identity.source,
            Some(identity.key_id),
            events,
            received_at,
        )
        .await
    }
    /// Trusted Rust hosts authenticate and authorize before invoking this API.
    pub async fn insert_server(
        &self,
        project: Uuid,
        source: &str,
        events: &[Event],
        received_at: DateTime<Utc>,
    ) -> Result<u64> {
        self.insert_events(project, source, None, events, received_at)
            .await
    }
    async fn insert_events(
        &self,
        project: Uuid,
        source: &str,
        key: Option<Uuid>,
        events: &[Event],
        received_at: DateTime<Utc>,
    ) -> Result<u64> {
        let tx = self.db.begin().await?;
        tx.query_one_raw(sql(
            "SELECT id FROM clickman_projects WHERE id=$1 FOR SHARE",
            vec![project.into()],
        ))
        .await?
        .ok_or_else(|| Error::Invalid("project not found".into()))?;
        if let Some(key) = key
            && tx.query_one_raw(sql("SELECT id FROM clickman_write_keys WHERE project_id=$1 AND id=$2 AND revoked_at IS NULL",vec![project.into(),key.into()])).await?.is_none() {
            return Err(Error::Invalid("write key revoked".into()));
        }
        let input:Vec<_>=events.iter().map(|e|json!({"message_id":e.message_id,"occurred_at":utc(e.occurred_at),"external_id":e.external_id,"event":e.event,"properties":e.properties,"context":e.context})).collect();
        let inserted=tx.query_all_raw(sql("INSERT INTO clickman_events(project_id,message_id,source,occurred_at,received_at,external_id,event,properties,context) SELECT $1,message_id,$2,occurred_at,$3,external_id,event,properties,context FROM jsonb_to_recordset($4) AS e(message_id uuid,occurred_at timestamptz,external_id text,event text,properties jsonb,context jsonb) ON CONFLICT(project_id,origin,message_id) DO NOTHING RETURNING message_id",vec![project.into(),source.into(),received_at.into(),json!(input).into()])).await?;
        let ids: Vec<Uuid> = inserted
            .iter()
            .map(|r| r.try_get("", "message_id"))
            .collect::<std::result::Result<_, _>>()?;
        // Protect other sources while a stopped/overloaded consumer has a sustained
        // backlog. The entire new batch rolls back; an all-duplicate retry still succeeds.
        if key.is_some() && !ids.is_empty() {
            let names: Vec<_> = events.iter().map(|event| event.event.clone()).collect();
            let overloaded = tx.query_one_raw(sql("SELECT 1 WHERE EXISTS(
                SELECT FROM clickman_segment_dependencies WHERE project_id=$1 AND NOT confirmed AND event=ANY($3))
                AND EXISTS(SELECT FROM clickman_segment_facts WHERE project_id=$1 AND source=$2 AND pending AND accepted_at<clock_timestamp()-interval '30 seconds' OFFSET 2047 LIMIT 1)",
                vec![project.into(), source.into(), names.into()])).await?.is_some();
            if overloaded {
                // The capture trigger has already matched predicates. Only new dirty facts
                // consume capacity; a replay can share a batch with unrelated analytics.
                let added_work = tx
                    .query_one_raw(sql(
                        "SELECT 1 FROM clickman_segment_facts WHERE project_id=$1 AND NOT confirmed
                     AND message_id=ANY($2) AND pending LIMIT 1",
                        vec![project.into(), ids.clone().into()],
                    ))
                    .await?
                    .is_some();
                if added_work {
                    return Err(Error::Capacity {
                        retry_after_seconds: 5,
                    });
                }
            }
        }
        if !ids.is_empty() {
            tx.execute_raw(sql("INSERT INTO clickman_deliveries(project_id,destination_id,message_id) SELECT $1,d.id,j.value::uuid FROM clickman_destinations d CROSS JOIN jsonb_array_elements_text($2) j WHERE d.project_id=$1 ON CONFLICT DO NOTHING",vec![project.into(),json!(ids).into()])).await?;
        }
        tx.commit().await?;
        Ok(ids.len() as u64)
    }

    pub async fn rotate(&self, project: Uuid, now: DateTime<Utc>) -> Result<u64> {
        let mut rotated = 0;
        loop {
            let tx = self.db.begin().await?;
            let p = crate::lock_rotation(&tx, project).await?;
            let settings: ProjectSettings =
                serde_json::from_value(p.settings).map_err(|e| Error::Invalid(e.to_string()))?;
            let cutoff = now - Duration::seconds(settings.rotation_lag_seconds.into());
            let raw=tx.query_all_raw(sql("SELECT message_id,occurred_at,external_id,event,properties,context FROM clickman_events WHERE origin='event' AND project_id=$1 AND rotated_at IS NULL AND received_at <= $2 ORDER BY received_at,message_id LIMIT $3",vec![project.into(),cutoff.into(),ROTATION_PAGE.into()])).await?;
            if raw.is_empty() {
                tx.commit().await?;
                break;
            }
            let mut names = BTreeSet::new();
            let mut keys = BTreeSet::new();
            let mut first_days: BTreeMap<String, NaiveDate> = BTreeMap::new();
            let mut parsed = Vec::with_capacity(raw.len());
            for r in raw {
                let message_id: Uuid = r.try_get("", "message_id")?;
                let at: DateTime<Utc> = r.try_get("", "occurred_at")?;
                let external: String = r.try_get("", "external_id")?;
                let event: String = r.try_get("", "event")?;
                let properties: Value = r.try_get("", "properties")?;
                let context: Value = r.try_get("", "context")?;
                let fields: BTreeMap<String, Value> = properties
                    .as_object()
                    .ok_or_else(|| Error::Invalid("invalid stored properties".into()))?
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .chain(
                        context
                            .as_object()
                            .ok_or_else(|| Error::Invalid("invalid stored context".into()))?
                            .iter()
                            .map(|(k, v)| (format!("context.{k}"), v.clone())),
                    )
                    .filter(|(_, v)| !v.is_null())
                    .collect();
                names.insert(event.clone());
                keys.extend(fields.keys().cloned());
                first_days
                    .entry(external.clone())
                    .and_modify(|d| *d = (*d).min(at.date_naive()))
                    .or_insert(at.date_naive());
                parsed.push((message_id, at, external, event, fields));
            }
            let indexed: BTreeSet<String> = tx.query_all_raw(sql("SELECT event FROM clickman_segment_sources WHERE project_id=$1 AND NOT confirmed AND phase<>'dormant' AND event IN (SELECT jsonb_array_elements_text($2))",vec![project.into(),json!(names).into()])).await?.into_iter().map(|row| row.try_get("", "event")).collect::<std::result::Result<_, _>>()?;
            let seed: Vec<_> = parsed.iter().filter(|(_,_,external,event,_)| external!="*" && indexed.contains(event)).map(|(id,at,external,event,fields)| json!({"id":id,"external_id":external,"event":event,"occurred_at":at,"fields":fields})).collect();
            if !seed.is_empty() {
                tx.execute_raw(sql(
                    "SELECT clickman_capture_segment_facts($1,false,$2,false)",
                    vec![project.into(), json!(seed).into()],
                ))
                .await?;
            }
            // A subscription can be paused after intake and before rotation. Rows
            // already indexed must still go into sealed/indexed chunks on that day.
            let raw_ids: Vec<_> = parsed.iter().map(|v| v.0).collect();
            let captured:BTreeSet<Uuid>=tx.query_all_raw(sql("SELECT message_id FROM clickman_segment_facts WHERE project_id=$1 AND NOT confirmed AND message_id=ANY($2)",vec![project.into(),raw_ids.into()])).await?.into_iter().map(|r|r.try_get("","message_id")).collect::<std::result::Result<_,_>>()?;
            let names = dictionary(&tx, project, "clickman_event_names", "name", names).await?;
            let keys = dictionary(&tx, project, "clickman_keys", "key", keys).await?;
            let input:Vec<_>=first_days.into_iter().map(|(external_id,first_seen_on)|json!({"external_id":external_id,"first_seen_on":first_seen_on})).collect();
            let actor_rows=tx.query_all_raw(sql("INSERT INTO clickman_actors(project_id,external_id,first_seen_on) SELECT $1,external_id,first_seen_on FROM jsonb_to_recordset($2) AS a(external_id text,first_seen_on date) ON CONFLICT(project_id,external_id) DO UPDATE SET first_seen_on=CASE WHEN clickman_actors.has_events THEN LEAST(clickman_actors.first_seen_on,EXCLUDED.first_seen_on) ELSE EXCLUDED.first_seen_on END,has_events=true RETURNING id,external_id",vec![project.into(),json!(input).into()])).await?;
            let actors: BTreeMap<String, i64> = actor_rows
                .into_iter()
                .map(|r| Ok((r.try_get("", "external_id")?, r.try_get("", "id")?)))
                .collect::<std::result::Result<_, sea_orm::DbErr>>()?;
            crate::identity::propagate_cohorts(&tx, project).await?;
            let mut groups: BTreeMap<(NaiveDate, i64, bool), Vec<Row>> = BTreeMap::new();
            let mut bits: BTreeMap<(i64, i32), Vec<u8>> = BTreeMap::new();
            for (message, at, external, event, fields) in &parsed {
                let day = at.date_naive();
                let actor = actors[external];
                let millis = at.timestamp_millis()
                    - day
                        .and_hms_opt(0, 0, 0)
                        .unwrap()
                        .and_utc()
                        .timestamp_millis();
                groups
                    .entry((
                        day,
                        names[event],
                        indexed.contains(event) || captured.contains(message),
                    ))
                    .or_default()
                    .push(Row {
                        millisecond: millis,
                        actor,
                        fields: fields.iter().map(|(k, v)| (keys[k], v.clone())).collect(),
                    });
                if external != "*" {
                    bits.entry((actor, day.year()))
                        .or_insert_with(|| vec![b'0'; 366])[day.ordinal0() as usize] = b'1';
                }
            }
            for ((day, event, indexed), rows) in &groups {
                append(&tx, project, *day, *event, rows.clone(), *indexed).await?;
                recount(&tx, project, *day, *event).await?;
            }
            let days:Vec<_>=bits.into_iter().map(|((actor,year),days)|json!({"actor":actor,"year":year,"days":String::from_utf8(days).expect("ascii bits")})).collect();
            tx.execute_raw(sql("INSERT INTO clickman_actor_days(project_id,actor_id,year,days)
                 SELECT $1,n.actor,n.year,n.days::varbit FROM jsonb_to_recordset($2) n(actor bigint,year integer,days text) ORDER BY n.actor,n.year
                 ON CONFLICT(project_id,actor_id,year) DO UPDATE SET days=clickman_actor_days.days | EXCLUDED.days",vec![project.into(),json!(days).into()])).await?;
            let ids: Vec<_> = parsed.iter().map(|p| p.0).collect();
            tx.execute_raw(sql("UPDATE clickman_events SET rotated_at=$3 WHERE origin='event' AND project_id=$1 AND message_id IN (SELECT value::uuid FROM jsonb_array_elements_text($2))",vec![project.into(),json!(ids).into(),now.into()])).await?;
            let count = parsed.len() as u64;
            tx.commit().await?;
            rotated += count;
            if count < ROTATION_PAGE as u64 {
                break;
            }
        }
        Ok(rotated)
    }

    pub async fn prune(&self, project: Uuid, now: DateTime<Utc>) -> Result<u64> {
        let tx = self.db.begin().await?;
        let p = crate::lock_rotation(&tx, project).await?;
        let settings: ProjectSettings =
            serde_json::from_value(p.settings).map_err(|e| Error::Invalid(e.to_string()))?;
        let deleted = crate::adapters::prune_inbox(
            &tx,
            project,
            now - Duration::days(settings.dedup_window_days.into()),
        )
        .await?;
        if let Some(retention) = settings.retention_days {
            let boundary = (now - Duration::days(retention.into()))
                .date_naive()
                .with_day(1)
                .unwrap();
            tx.execute_raw(sql(
                "DELETE FROM clickman_chunks WHERE project_id=$1 AND day<$2",
                vec![project.into(), boundary.into()],
            ))
            .await?;
            tx.execute_raw(sql(
                "DELETE FROM clickman_daily_counts WHERE project_id=$1 AND day<$2",
                vec![project.into(), boundary.into()],
            ))
            .await?;
            tx.execute_raw(sql(
                "DELETE FROM clickman_actor_days WHERE project_id=$1 AND year<$2",
                vec![project.into(), boundary.year().into()],
            ))
            .await?;
            let prefix = boundary.ordinal0() as usize;
            let mask = format!("{}{}", "0".repeat(prefix), "1".repeat(366 - prefix));
            tx.execute_raw(sql("UPDATE clickman_actor_days SET days=days & $3::varbit WHERE project_id=$1 AND year=$2",vec![project.into(),boundary.year().into(),mask.into()])).await?;
            tx.execute_raw(sql(
                "DELETE FROM clickman_actor_days WHERE project_id=$1 AND bit_count(days)=0",
                vec![project.into()],
            ))
            .await?;
        }
        tx.commit().await?;
        Ok(deleted)
    }

    pub async fn erase(&self, project: Uuid, external: &str, now: DateTime<Utc>) -> Result<bool> {
        if external == "*" || external.trim().is_empty() {
            return Err(Error::Invalid(
                "the anonymous actor cannot be erased".into(),
            ));
        }
        let tx = self.db.begin().await?;
        tx.execute_raw(sql(
            "SELECT pg_advisory_xact_lock(hashtextextended($1::uuid::text,955))",
            vec![project.into()],
        ))
        .await?;
        lock_project(&tx, project).await?;
        let family = crate::identity::identity_family(&tx, project, external).await?;
        let campaigns = crate::identity::erase_campaign_data(&tx, project, &family).await?;
        let raw = tx
            .execute_raw(sql(
                "DELETE FROM clickman_events WHERE origin='event' AND project_id=$1 AND external_id IN (SELECT value FROM jsonb_array_elements_text($2))",
                vec![project.into(), json!(family).into()],
            ))
            .await?
            .rows_affected();
        let actors = tx
            .query_all_raw(sql(
                "SELECT id FROM clickman_actors WHERE project_id=$1 AND external_id IN (SELECT value FROM jsonb_array_elements_text($2)) ORDER BY id",
                vec![project.into(), json!(family).into()],
            ))
            .await?;
        let has_actors = !actors.is_empty();
        for actor in actors {
            let actor: i64 = actor.try_get("", "id")?;
            tx.execute_raw(sql(
                "DELETE FROM clickman_segment_entries WHERE project_id=$1 AND actor_id=$2",
                vec![project.into(), actor.into()],
            ))
            .await?;
            tx.execute_raw(sql(
                "DELETE FROM clickman_segment_facts WHERE project_id=$1 AND actor_id=$2",
                vec![project.into(), actor.into()],
            ))
            .await?;
            tx.execute_raw(sql(
                "DELETE FROM clickman_segment_members WHERE project_id=$1 AND actor_id=$2",
                vec![project.into(), actor.into()],
            ))
            .await?;
            let activity=tx.query_all_raw(sql("SELECT year,days::text AS days FROM clickman_actor_days WHERE project_id=$1 AND actor_id=$2",vec![project.into(),actor.into()])).await?;
            for a in activity {
                let year: i32 = a.try_get("", "year")?;
                let days: String = a.try_get("", "days")?;
                let january = NaiveDate::from_ymd_opt(year, 1, 1)
                    .ok_or_else(|| Error::Invalid("invalid activity year".into()))?;
                for (offset, bit) in days.bytes().enumerate().filter(|(_, b)| *b == b'1') {
                    let _ = bit;
                    let day = january + Duration::days(offset as i64);
                    let chunks=tx.query_all_raw(sql("SELECT event_name_id,seq,payload FROM clickman_chunks WHERE project_id=$1 AND day=$2",vec![project.into(),day.into()])).await?;
                    let mut touched = BTreeSet::new();
                    for chunk in chunks {
                        let event: i64 = chunk.try_get("", "event_name_id")?;
                        let seq: i32 = chunk.try_get("", "seq")?;
                        let payload: Vec<u8> = chunk.try_get("", "payload")?;
                        let rows = decode(&payload)?;
                        let kept: Vec<_> =
                            rows.iter().filter(|r| r.actor != actor).cloned().collect();
                        if kept.len() == rows.len() {
                            continue;
                        }
                        if kept.is_empty() {
                            tx.execute_raw(sql("DELETE FROM clickman_chunks WHERE project_id=$1 AND day=$2 AND event_name_id=$3 AND seq=$4",vec![project.into(),day.into(),event.into(),seq.into()])).await?;
                        } else {
                            save_chunk(&tx, project, day, event, seq, &kept).await?;
                        }
                        touched.insert(event);
                    }
                    for event in touched {
                        recount(&tx, project, day, event).await?;
                    }
                }
            }
            tx.execute_raw(sql(
                "DELETE FROM clickman_actor_days WHERE project_id=$1 AND actor_id=$2",
                vec![project.into(), actor.into()],
            ))
            .await?;
            tx.execute_raw(sql("UPDATE clickman_actors SET external_id=NULL,erased_at=$3,merged_into_id=NULL WHERE project_id=$1 AND id=$2",vec![project.into(),actor.into(),now.into()])).await?;
        }
        tx.execute_raw(sql(
            "DELETE FROM clickman_reports WHERE project_id=$1",
            vec![project.into()],
        ))
        .await?;
        tx.commit().await?;
        Ok(campaigns || raw > 0 || has_actors)
    }
}

async fn dictionary(
    db: &impl ConnectionTrait,
    project: Uuid,
    table: &str,
    column: &str,
    keys: BTreeSet<String>,
) -> Result<BTreeMap<String, i64>> {
    let values = json!(keys);
    db.execute_raw(sql(&format!("INSERT INTO {table}(project_id,{column}) SELECT $1,value FROM jsonb_array_elements_text($2) ON CONFLICT(project_id,{column}) DO NOTHING"),vec![project.into(),values.clone().into()])).await?;
    db.query_all_raw(sql(&format!("SELECT id,{column} AS value FROM {table} WHERE project_id=$1 AND {column} IN (SELECT value FROM jsonb_array_elements_text($2))"),vec![project.into(),values.into()])).await?.into_iter().map(|r|Ok((r.try_get("","value")?,r.try_get("","id")?))).collect()
}

async fn append(
    db: &impl ConnectionTrait,
    project: Uuid,
    day: NaiveDate,
    event: i64,
    mut rows: Vec<Row>,
    indexed: bool,
) -> Result<()> {
    let last=db.query_one_raw(sql("SELECT seq,events,payload,segment_indexed FROM clickman_chunks WHERE project_id=$1 AND day=$2 AND event_name_id=$3 ORDER BY seq DESC LIMIT 1",vec![project.into(),day.into(),event.into()])).await?;
    let mut seq = 1i32;
    if let Some(last) = last {
        seq = last.try_get("", "seq")?;
        if last.try_get::<i32>("", "events")? < CHUNK_EVENTS as i32
            && last.try_get::<bool>("", "segment_indexed")? == indexed
        {
            let payload: Vec<u8> = last.try_get("", "payload")?;
            let mut existing = decode(&payload)?;
            existing.append(&mut rows);
            rows = existing;
        } else {
            seq += 1;
        }
    }
    rows.sort_by_key(|r| r.millisecond);
    for (offset, chunk) in partition(&rows)?.into_iter().enumerate() {
        let number = seq + offset as i32;
        save_chunk(db, project, day, event, number, chunk).await?;
        if indexed {
            db.execute_raw(sql("UPDATE clickman_chunks SET segment_indexed=true WHERE project_id=$1 AND day=$2 AND event_name_id=$3 AND seq=$4 AND NOT segment_indexed",vec![project.into(),day.into(),event.into(),number.into()])).await?;
        }
    }
    Ok(())
}

async fn save_chunk(
    db: &impl ConnectionTrait,
    project: Uuid,
    day: NaiveDate,
    event: i64,
    seq: i32,
    rows: &[Row],
) -> Result<()> {
    let keys: BTreeSet<i64> = rows.iter().flat_map(|r| r.fields.keys().copied()).collect();
    let payload = encode(rows)?;
    db.execute_raw(sql("INSERT INTO clickman_chunks(project_id,day,event_name_id,seq,events,key_ids,payload) VALUES($1,$2,$3,$4,$5,ARRAY(SELECT value::bigint FROM jsonb_array_elements_text($6)),$7) ON CONFLICT(project_id,day,event_name_id,seq) DO UPDATE SET events=EXCLUDED.events,key_ids=EXCLUDED.key_ids,payload=EXCLUDED.payload",vec![project.into(),day.into(),event.into(),seq.into(),(rows.len() as i32).into(),json!(keys).into(),payload.into()])).await?;
    Ok(())
}

async fn recount(
    db: &impl ConnectionTrait,
    project: Uuid,
    day: NaiveDate,
    event: i64,
) -> Result<()> {
    let chunks=db.query_all_raw(sql("SELECT payload FROM clickman_chunks WHERE project_id=$1 AND day=$2 AND event_name_id=$3",vec![project.into(),day.into(),event.into()])).await?;
    let anonymous = db
        .query_one_raw(sql(
            "SELECT id FROM clickman_actors WHERE project_id=$1 AND external_id='*'",
            vec![project.into()],
        ))
        .await?
        .map(|r| r.try_get::<i64>("", "id"))
        .transpose()?;
    let mut events = 0i64;
    let mut actors = BTreeSet::new();
    for c in chunks {
        let payload: Vec<u8> = c.try_get("", "payload")?;
        let rows = decode(&payload)?;
        events += rows.len() as i64;
        actors.extend(
            rows.iter()
                .map(|r| r.actor)
                .filter(|a| Some(*a) != anonymous),
        );
    }
    if events == 0 {
        db.execute_raw(sql(
            "DELETE FROM clickman_daily_counts WHERE project_id=$1 AND day=$2 AND event_name_id=$3",
            vec![project.into(), day.into(), event.into()],
        ))
        .await?;
    } else {
        db.execute_raw(sql("INSERT INTO clickman_daily_counts(project_id,day,event_name_id,events,actors) VALUES($1,$2,$3,$4,$5) ON CONFLICT(project_id,day,event_name_id) DO UPDATE SET events=EXCLUDED.events,actors=EXCLUDED.actors",vec![project.into(),day.into(),event.into(),events.into(),(actors.len() as i64).into()])).await?;
    }
    Ok(())
}
