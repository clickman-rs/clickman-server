use clickman_storage::{Result, Storage, sql};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde_json::Value;
use uuid::Uuid;

pub async fn definitions(storage: &Storage, project: Uuid) -> Result<Vec<Value>> {
    rows(
        storage,
        "SELECT (to_jsonb(c)-'definition') || c.definition AS data
        FROM clickman_campaigns c WHERE project_id=$1 ORDER BY name,id",
        vec![project.into()],
    )
    .await
}
pub async fn templates(storage: &Storage, project: Uuid) -> Result<Vec<Value>> {
    rows(
        storage,
        "SELECT DISTINCT ON (key) to_jsonb(t) AS data FROM (
            SELECT project_id,key,version,channel,definition,created_at
            FROM clickman_message_templates WHERE project_id=$1
         ) t ORDER BY key,version DESC",
        vec![project.into()],
    )
    .await
}
pub async fn history(
    storage: &Storage,
    project: Uuid,
    campaign: Uuid,
    kind: &str,
    offset: i32,
) -> Result<Vec<Value>> {
    let query=match kind {
        "participants"=>"SELECT jsonb_build_object('recipient',recipient,'joined_at',joined_at) AS data FROM clickman_campaign_members
            WHERE project_id=$1 AND campaign_id=$2 ORDER BY joined_at,recipient LIMIT 100 OFFSET $3",
        "jobs"=>"SELECT (to_jsonb(j)-'definition'-'lease') || jsonb_build_object('action_name',COALESCE(j.definition->>'action',j.definition->>'template'),'reason',CASE WHEN j.status='pending' AND parent.status <> 'succeeded' THEN 'Waiting for ' || parent.action_key || ' (' || parent.status || ')' ELSE j.reason END) AS data FROM clickman_campaign_action_runs j LEFT JOIN clickman_campaign_action_runs parent ON parent.id=j.depends_on WHERE j.project_id=$1 AND j.campaign_id=$2 ORDER BY j.created_at DESC,j.id LIMIT 100 OFFSET $3",
        "releases"=>"SELECT (to_jsonb(r)-'receipts') || jsonb_build_object('step',j.step,'action_key',j.action_key,'sent_at',null,'delivered_at',null,'opened_at',null) || r.receipts AS data FROM clickman_message_deliveries r JOIN clickman_campaign_action_runs j ON j.id=r.action_run_id
            WHERE r.project_id=$1 AND j.campaign_id=$2 ORDER BY r.created_at DESC,r.id LIMIT 100 OFFSET $3",
        _=>return Err(crate::campaigns::invalid("unknown history tab"))
    };
    rows(
        storage,
        query,
        vec![project.into(), campaign.into(), offset.max(0).into()],
    )
    .await
}
async fn rows(storage: &Storage, query: &str, args: Vec<sea_orm::Value>) -> Result<Vec<Value>> {
    storage
        .connection()
        .query_all_raw(sql(query, args))
        .await?
        .into_iter()
        .map(|r| Ok(r.try_get("", "data")?))
        .collect()
}
/// A provider receipt may arrive before the send response or after a crash.
pub async fn mail_receipt(
    storage: &Storage,
    project: Uuid,
    id: Uuid,
    provider: &str,
    kind: &str,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<bool> {
    let tx = storage.connection().begin().await?;
    let row=tx.query_one_raw(sql("UPDATE clickman_message_deliveries SET provider_id=$3,receipts=jsonb_strip_nulls(jsonb_build_object(
        'sent_at',$4::timestamptz,'delivered_at',CASE WHEN $5='Delivery' THEN $4::timestamptz END,
        'opened_at',CASE WHEN $5='Open' THEN $4::timestamptz END)) || receipts
        WHERE project_id=$1 AND id=$2 AND type='email' AND (provider_id IS NULL OR provider_id=$3) RETURNING action_run_id",
        vec![project.into(),id.into(),provider.into(),at.into(),kind.into()])).await?;
    let Some(row) = row else { return Ok(false) };
    tx.execute_raw(sql("UPDATE clickman_campaign_action_runs SET status=CASE WHEN $2='Bounce' OR reason='email bounced' THEN 'failed' ELSE 'succeeded' END,
        reason=CASE WHEN $2='Bounce' OR reason='email bounced' THEN 'email bounced' END,result=jsonb_build_object('provider_id',$3::text),lease=NULL,lease_until=NULL
        WHERE id=$1",vec![row.try_get::<Uuid>("","action_run_id")?.into(),kind.into(),provider.into()])).await?;
    tx.commit().await?;
    Ok(true)
}
pub use clickman_storage::erase_campaign_recipient as erase_recipient;
pub async fn retry(
    storage: &Storage,
    project: Uuid,
    id: Uuid,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<bool> {
    let changed=storage.connection().execute_raw(sql("UPDATE clickman_campaign_action_runs SET status='pending',next_attempt_at=$3,reason=NULL
        WHERE project_id=$1 AND id=$2 AND status='failed' AND reason IS DISTINCT FROM 'email bounced'",vec![project.into(),id.into(),now.into()])).await?;
    Ok(changed.rows_affected() == 1)
}
