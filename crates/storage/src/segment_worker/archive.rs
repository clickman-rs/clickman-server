use super::*;
use chrono::NaiveDate;
use clickman_analytics::decode;

/// Seed an event's actor index before enabling rules that depend on it. Raw input
/// arriving while this cursor advances is captured by the same ingest transaction.
pub(super) async fn seed_source(
    store: &Storage,
    tx: &DatabaseTransaction,
    project: Uuid,
    _now: DateTime<Utc>,
) -> Result<bool> {
    let Some(row) = tx.query_one_raw(sql("SELECT confirmed,event,phase,cursor_id,coverage_from FROM clickman_segment_sources WHERE project_id=$1 AND phase IN ('raw','archive') ORDER BY served_at,confirmed,event LIMIT 1 FOR UPDATE SKIP LOCKED",vec![project.into()])).await? else {return Ok(false)};
    let confirmed: bool = row.try_get("", "confirmed")?;
    let name: String = row.try_get("", "event")?;
    let phase: String = row.try_get("", "phase")?;
    let cursor: Option<Uuid> = row.try_get("", "cursor_id")?;
    let from: DateTime<Utc> = row.try_get("", "coverage_from")?;
    let (next, phase) = if phase == "raw" {
        let query = if confirmed {
            "SELECT message_id AS id,external_id,occurred_at,'{}'::jsonb AS fields FROM clickman_events
             WHERE project_id=$1 AND origin='host' AND event=$2 AND ($3::uuid IS NULL OR message_id>$3) AND occurred_at>=$4 ORDER BY message_id LIMIT 256"
        } else {
            "SELECT message_id AS id,external_id,occurred_at,clickman_event_fields(properties,context) AS fields FROM clickman_events
             WHERE project_id=$1 AND origin='event' AND event=$2 AND ($3::uuid IS NULL OR message_id>$3) AND rotated_at IS NULL AND external_id<>'*' AND occurred_at>=$4 ORDER BY message_id LIMIT 256"
        };
        let rows = tx
            .query_all_raw(sql(
                query,
                vec![
                    project.into(),
                    name.clone().into(),
                    cursor.into(),
                    from.into(),
                ],
            ))
            .await?;
        let mut values = Vec::with_capacity(rows.len());
        let mut last = None;
        for row in rows {
            let id: Uuid = row.try_get("", "id")?;
            last = Some(id);
            values.push(json!({"id":id,"external_id":row.try_get::<String>("","external_id")?,"event":name,"occurred_at":row.try_get::<DateTime<Utc>>("","occurred_at")?,"fields":row.try_get::<Value>("","fields")?}));
        }
        if !values.is_empty() {
            tx.execute_raw(sql(
                "SELECT clickman_capture_segment_facts($1,$2,$3,false)",
                vec![project.into(), confirmed.into(), json!(values).into()],
            ))
            .await?;
        }
        if values.len() == 256 {
            (last, "raw")
        } else {
            (None, if confirmed { "ready" } else { "archive" })
        }
    } else {
        let (next, more) = store
            .adapter
            .seed_segment_archive(tx, project, &name, cursor, from)
            .await?;
        (next, if more { "archive" } else { "ready" })
    };
    tx.execute_raw(sql("UPDATE clickman_segment_sources SET cursor_id=$4,phase=$5,served_at=clock_timestamp() WHERE project_id=$1 AND confirmed=$2 AND event=$3",vec![project.into(),confirmed.into(),name.into(),next.into(),phase.into()])).await?;
    Ok(true)
}

pub(crate) async fn postgres_archive(
    tx: &DatabaseTransaction,
    project: Uuid,
    name: &str,
    from: DateTime<Utc>,
) -> Result<bool> {
    let Some(chunk)=tx.query_one_raw(sql("SELECT c.day,c.event_name_id,c.seq,c.payload FROM clickman_chunks c JOIN clickman_event_names n ON n.project_id=c.project_id AND n.id=c.event_name_id WHERE c.project_id=$1 AND n.name=$2 AND c.day>=$3 AND NOT c.segment_indexed ORDER BY c.day,c.seq LIMIT 1 FOR UPDATE OF c",vec![project.into(),name.into(),from.date_naive().into()])).await? else{return Ok(false)};
    let day: NaiveDate = chunk.try_get("", "day")?;
    let event: i64 = chunk.try_get("", "event_name_id")?;
    let seq: i32 = chunk.try_get("", "seq")?;
    let rows = decode(&chunk.try_get::<Vec<u8>>("", "payload")?)?;
    let keys: BTreeSet<_> = rows.iter().flat_map(|r| r.fields.keys().copied()).collect();
    let names:BTreeMap<i64,String>=tx.query_all_raw(sql("SELECT id,key FROM clickman_keys WHERE project_id=$1 AND id IN(SELECT value::bigint FROM jsonb_array_elements_text($2))",vec![project.into(),json!(keys).into()])).await?.into_iter().map(|r|Ok((r.try_get("","id")?,r.try_get("","key")?))).collect::<Result<_>>()?;
    let midnight = day
        .and_hms_opt(0, 0, 0)
        .expect("valid day")
        .and_utc()
        .timestamp_millis();
    let data: Vec<_> = rows
        .into_iter()
        .map(|row| {
            let fields: BTreeMap<_, _> = row
                .fields
                .into_iter()
                .filter_map(|(k, v)| names.get(&k).map(|n| (n, v)))
                .collect();
            json!({"actor":row.actor,"at":midnight+row.millisecond,"fields":fields})
        })
        .collect();
    // Legacy chunks predate message IDs in the compressed format. This immutable
    // page is marked indexed in the same commit as its facts, exactly once.
    tx.execute_raw(sql("INSERT INTO clickman_segment_facts(project_id,confirmed,message_id,actor_id,event,occurred_at,fields,pending)
        SELECT $1,false,gen_random_uuid(),n.actor,$2,to_timestamp(n.at/1000.0),n.fields,false FROM jsonb_to_recordset($3) n(actor bigint,at bigint,fields jsonb)
        JOIN clickman_actors a ON a.project_id=$1 AND a.id=n.actor AND a.external_id<>'*'",vec![project.into(),name.into(),json!(data).into()])).await?;
    tx.execute_raw(sql("UPDATE clickman_chunks SET segment_indexed=true WHERE project_id=$1 AND day=$2 AND event_name_id=$3 AND seq=$4",vec![project.into(),day.into(),event.into(),seq.into()])).await?;
    Ok(true)
}
