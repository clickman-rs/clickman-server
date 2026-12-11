use super::*;

/// Runnable tenants are discovered in one indexed query per consumer, including on
/// an empty installation. Idle projects do not cause individual worker transactions.
#[derive(Debug, Clone, Copy)]
pub enum WorkKind {
    Events(i32, i32),
    Build,
    Reports,
    Campaign,
    Maintenance,
}
impl Storage {
    pub async fn runnable_projects(
        &self,
        scope: Option<Uuid>,
        kind: WorkKind,
        now: DateTime<Utc>,
    ) -> Result<Vec<Uuid>> {
        use WorkKind::*;
        let mut args = vec![scope.into()];
        let predicate = match kind {
            Events(a, b) => {
                args.extend([now.into(), i64::from(a).into(), i64::from(b).into()]);
                // The unscoped worker can skip every tenant if both partial indexes are empty.
                // LIMIT keeps each tenant probe bounded. CASE checks its lease only for real work.
                "AND ($1::uuid IS NOT NULL
                    OR (SELECT 1 FROM clickman_segment_facts WHERE pending
                        ORDER BY project_id,(actor_id % 4),seq LIMIT 1) IS NOT NULL
                    OR (SELECT 1 FROM clickman_segment_members WHERE candidate AND due_at IS NOT NULL
                        ORDER BY project_id,(actor_id % 4),due_at LIMIT 1) IS NOT NULL)
                 AND EXISTS (
                    SELECT FROM clickman_projects m,unnest(ARRAY[$3::bigint,$4::bigint]) shard
                    WHERE m.id=p.id AND COALESCE(m.settings->>'segment_mode','live')<>'legacy' AND CASE WHEN
                        (SELECT 1 FROM clickman_segment_facts f
                         WHERE f.project_id=p.id AND f.pending AND f.actor_id%4=shard
                         ORDER BY f.seq LIMIT 1) IS NOT NULL
                        OR (SELECT 1 FROM clickman_segment_members st
                            JOIN clickman_segments s ON st.candidate AND s.id=st.segment_id AND s.enabled AND s.revision=st.revision
                            WHERE st.project_id=p.id AND st.actor_id%4=shard AND st.due_at<=$2
                            ORDER BY st.due_at LIMIT 1) IS NOT NULL
                    THEN clickman_lane_ready(p.id,'live-'||shard::text,$2) ELSE false END)"
            }
            Build => {
                args.push(now.into());
                "AND EXISTS (
                    SELECT FROM clickman_projects m WHERE m.id=p.id AND COALESCE(m.settings->>'segment_mode','live')<>'legacy' AND CASE WHEN
                        EXISTS(SELECT FROM clickman_worker_jobs b WHERE b.kind='build' AND b.project_id=p.id)
                        OR EXISTS(SELECT FROM clickman_segment_sources src WHERE src.project_id=p.id AND src.phase IN ('raw','archive'))
                        OR (COALESCE(m.settings->>'segment_mode','live')='live' AND EXISTS(SELECT FROM clickman_segment_entries t
                            JOIN clickman_segments s ON NOT t.published AND s.id=t.segment_id AND s.enabled AND s.ready_revision=t.revision AND s.revision=t.revision
                            WHERE t.project_id=p.id))
                    THEN clickman_lane_ready(p.id,'build',$2) ELSE false END)"
            }
            Reports => {
                "AND p.id IN (SELECT project_id FROM clickman_worker_jobs WHERE kind='refresh' AND status IN ('pending','running'))"
            }
            Campaign => {
                args.push(now.into());
                // Stop at the first eligible row for each project without collecting the whole inbox.
                "AND ($1::uuid IS NOT NULL
                    OR (SELECT 1 FROM clickman_events WHERE campaign_pending ORDER BY project_id,campaign_seq LIMIT 1) IS NOT NULL
                    OR (SELECT 1 FROM clickman_campaign_action_runs WHERE status IN ('pending','running','sending')
                        ORDER BY project_id,next_attempt_at,id LIMIT 1) IS NOT NULL)
                 AND ((SELECT 1 FROM clickman_events e WHERE e.project_id=p.id AND e.campaign_pending
                       ORDER BY e.campaign_seq LIMIT 1) IS NOT NULL
                    OR (SELECT 1 FROM clickman_campaign_action_runs j WHERE j.project_id=p.id AND j.status IN ('pending','running','sending')
                        AND j.next_attempt_at<=$2 AND (j.lease_until IS NULL OR j.lease_until<=$2)
                        ORDER BY j.next_attempt_at,j.id LIMIT 1) IS NOT NULL)"
            }
            Maintenance => "",
        };
        let query = format!(
            "SELECT p.id FROM clickman_projects p WHERE ($1::uuid IS NULL OR p.id=$1) {predicate} ORDER BY p.id"
        );
        self.connection()
            .query_all_raw(sql(&query, args))
            .await?
            .into_iter()
            .map(|row| Ok(row.try_get("", "id")?))
            .collect()
    }
}
