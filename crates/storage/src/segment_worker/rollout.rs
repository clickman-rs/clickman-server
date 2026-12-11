use super::*;
use sea_orm::QueryResult;

impl Storage {
    /// Counts both sides independently. A mismatch is one actor whose membership
    /// differs for the currently configured revision of one enabled rule.
    pub async fn compare_segments(&self, p: Uuid) -> Result<Value> {
        let tx = self.connection().begin().await?;
        let report = comparison(&tx, p).await?;
        tx.commit().await?;
        Ok(report)
    }
    pub async fn set_segment_mode(&self, p: Uuid, target: &str) -> Result<()> {
        if !matches!(target, "legacy" | "shadow" | "live") {
            return Err(Error::Invalid("choose legacy, shadow or live".into()));
        }
        let tx = self.connection().begin().await?;
        let prev = tx
            .query_one_raw(sql(
                "SELECT COALESCE(settings->>'segment_mode','live') AS mode FROM clickman_projects WHERE id=$1 FOR UPDATE",
                vec![p.into()],
            ))
            .await?
            .ok_or_else(|| Error::Invalid("project not found".into()))?
            .try_get::<String>("", "mode")?;
        if prev == target {
            return Ok(());
        }
        if target == "live" {
            let report = comparison(&tx, p).await?;
            if prev != "shadow"
                || report["differences"] != 0
                || report["building"] != 0
                || report["pending"] != 0
            {
                return Err(Error::Invalid(format!(
                    "complete shadow comparison before cutover: {report}"
                )));
            }
            // Shadow transitions were never external promises. The legacy producer
            // owns everything before this boundary.
            tx.execute_raw(sql(
                "DELETE FROM clickman_segment_entries WHERE NOT published AND project_id=$1",
                vec![p.into()],
            ))
            .await?;
            tx.execute_raw(sql("UPDATE clickman_segment_members st SET entries=m.entries FROM clickman_segment_members m WHERE st.candidate AND NOT m.candidate AND st.project_id=$1 AND m.project_id=st.project_id AND m.segment_id=st.segment_id AND m.actor_id=st.actor_id AND m.revision=st.revision",vec![p.into()])).await?;
        }
        if prev == "live" {
            if tx
                .query_one_raw(sql(
                    "SELECT 1 FROM clickman_segment_entries WHERE NOT published AND project_id=$1 LIMIT 1",
                    vec![p.into()],
                ))
                .await?
                .is_some()
            {
                return Err(Error::Invalid(
                    "drain outstanding transitions before switching publisher".into(),
                ));
            }
            tx.execute_raw(sql("INSERT INTO clickman_segment_members(project_id,segment_id,actor_id,revision,present,entries,entered_at,evaluated_at)
              SELECT st.project_id,st.segment_id,st.actor_id,st.revision,st.present,st.entries,st.evaluated_at,st.evaluated_at FROM clickman_segment_members st JOIN clickman_segments s ON s.id=st.segment_id AND s.revision=st.revision WHERE st.candidate AND st.project_id=$1
              ON CONFLICT(project_id,segment_id,revision,actor_id,candidate) DO UPDATE SET revision=excluded.revision,present=excluded.present,entries=excluded.entries,evaluated_at=excluded.evaluated_at",vec![p.into()])).await?;
        }
        tx.execute_raw(sql(
            "UPDATE clickman_projects SET settings=jsonb_set(settings,'{segment_mode}',to_jsonb($2::text)) WHERE id=$1",
            vec![p.into(), target.into()],
        ))
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

async fn comparison(tx: &DatabaseTransaction, p: Uuid) -> Result<Value> {
    let r:QueryResult=tx.query_one_raw(sql("WITH reference AS (SELECT m.segment_id,m.actor_id FROM clickman_segment_members m JOIN clickman_segments s ON NOT m.candidate AND s.id=m.segment_id AND s.revision=m.revision AND s.enabled WHERE m.project_id=$1 AND m.present),
      candidate AS (SELECT m.segment_id,m.actor_id FROM clickman_segment_members m JOIN clickman_segments s ON m.candidate AND s.id=m.segment_id AND s.revision=m.revision AND s.enabled WHERE m.project_id=$1 AND m.present)
      SELECT (SELECT count(*) FROM reference) AS reference,(SELECT count(*) FROM candidate) AS candidate,
        (SELECT count(*) FROM reference r FULL JOIN candidate c USING(segment_id,actor_id) WHERE r.actor_id IS NULL OR c.actor_id IS NULL) AS differences,
        (SELECT count(*) FROM clickman_worker_jobs WHERE kind='build' AND project_id=$1) AS building,(SELECT count(*) FROM clickman_segment_facts WHERE project_id=$1 AND pending) AS pending",vec![p.into()])).await?.expect("aggregate");
    let mut data = serde_json::Map::new();
    for col in [
        "reference",
        "candidate",
        "differences",
        "building",
        "pending",
    ] {
        data.insert(col.to_owned(), json!(r.try_get::<i64>("", col)?));
    }
    Ok(Value::Object(data))
}
