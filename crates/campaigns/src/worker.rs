use crate::{
    actions::{Command, Failure, Registry},
    campaigns::{Step, advance, invalid},
    templates::Template,
};
use chrono::{DateTime, Utc};
use clickman_storage::{Result, Storage, sql};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde_json::{Value, json};
use uuid::Uuid;

struct Job {
    id: Uuid,
    project: Uuid,
    campaign: Uuid,
    campaign_key: String,
    in_audience: bool,
    recipient: String,
    step: Step,
    event: Value,
    lease: Uuid,
    now: DateTime<Utc>,
}
impl Job {
    fn command(&self) -> Command<'_> {
        Command {
            project: self.project,
            campaign: self.campaign,
            campaign_key: &self.campaign_key,
            step: &self.step.key,
            recipient: &self.recipient,
            id: self.id,
            settings: &self.step.settings,
            event: &self.event,
            now: self.now,
        }
    }
}
async fn lease(
    storage: &Storage,
    project: Uuid,
    now: DateTime<Utc>,
    interactive: bool,
    keys: &[String],
) -> Result<Option<Job>> {
    let tx = storage.connection().begin().await?;
    // An expired send may already have reached the provider. A receipt or an
    // operator investigation can reconcile it; never submit it blindly again.
    tx.execute_raw(sql("UPDATE clickman_campaign_action_runs SET status='uncertain',reason='provider acceptance unknown',lease=NULL,lease_until=NULL
      WHERE project_id=$1 AND status='sending' AND lease_until<=$2",vec![project.into(),now.into()])).await?;
    let row=tx.query_one_raw(sql("SELECT j.id,j.campaign_id,j.recipient,j.definition,CASE WHEN e.origin='segment' THEN e.properties ELSE '{}'::jsonb END AS data,c.key AS campaign_key, ((c.definition->>'audience_campaign') IS NULL OR EXISTS(SELECT FROM clickman_campaigns cohort JOIN clickman_campaign_members m ON m.campaign_id=cohort.id WHERE cohort.project_id=j.project_id AND cohort.key=(c.definition->>'audience_campaign') AND m.recipient=j.recipient)) AS in_audience FROM clickman_campaign_action_runs j
      JOIN clickman_campaigns c ON c.id=j.campaign_id JOIN clickman_events e ON e.campaign_seq=j.event_seq
      WHERE j.project_id=$1 AND (NOT $3 OR j.definition->>'action'=ANY($4) OR 'in_app'=(SELECT t.channel FROM clickman_message_templates t WHERE t.project_id=j.project_id AND t.key=j.definition->>'template' ORDER BY t.version DESC LIMIT 1)) AND j.status IN ('pending','running') AND j.next_attempt_at<=$2 AND (j.lease_until IS NULL OR j.lease_until<=$2)
        AND (j.depends_on IS NULL OR EXISTS(SELECT FROM clickman_campaign_action_runs parent WHERE parent.id=j.depends_on AND parent.status='succeeded'))
        AND c.state IN ('active','closed') AND (j.definition->>'requires' IS NULL OR EXISTS
          (SELECT FROM clickman_campaign_action_runs p WHERE p.campaign_id=j.campaign_id AND p.recipient=j.recipient
           AND p.step=j.definition->>'requires' AND ((j.definition->>'requires_action' IS NULL AND p.depends_on IS NULL) OR p.action_key=j.definition->>'requires_action') AND p.status='succeeded'))
      ORDER BY j.next_attempt_at,j.id LIMIT 1 FOR UPDATE OF j SKIP LOCKED",vec![project.into(),now.into(),interactive.into(),keys.to_vec().into()])).await?;
    let Some(row) = row else { return Ok(None) };
    let job = Job {
        id: row.try_get("", "id")?,
        project,
        campaign: row.try_get("", "campaign_id")?,
        campaign_key: row.try_get("", "campaign_key")?,
        in_audience: row.try_get("", "in_audience")?,
        recipient: row.try_get("", "recipient")?,
        step: serde_json::from_value(row.try_get("", "definition")?).map_err(invalid)?,
        event: row.try_get("", "data")?,
        lease: Uuid::new_v4(),
        now,
    };
    tx.execute_raw(sql("UPDATE clickman_campaign_action_runs SET status='running',attempts=attempts+1,lease=$2,lease_until=$3+interval '90 seconds' WHERE id=$1",
        vec![job.id.into(),job.lease.into(),now.into()])).await?;
    tx.commit().await?;
    Ok(Some(job))
}

struct Snapshot {
    key: String,
    version: i32,
    channel: String,
    data: Value,
}
impl Snapshot {
    async fn save(&self, db: &impl ConnectionTrait, job: &Job) -> Result<Uuid> {
        let row=db.query_one_raw(sql("INSERT INTO clickman_message_deliveries(id,action_run_id,project_id,recipient,template_key,template_version,type,data,created_at)
            VALUES(gen_random_uuid(),$1,$2,$3,$4,$5,$6,$7,$8)
            ON CONFLICT(project_id,action_run_id,type) DO UPDATE SET action_run_id=EXCLUDED.action_run_id RETURNING id",
            vec![job.id.into(),job.project.into(),job.recipient.clone().into(),self.key.clone().into(),self.version.into(),self.channel.clone().into(),self.data.clone().into(),job.now.into()])).await?.expect("release id");
        Ok(row.try_get("", "id")?)
    }
}

fn retry(_: clickman_storage::Error) -> Failure {
    Failure::Retry("campaign storage is unavailable".into())
}
async fn execute(
    storage: &Storage,
    registry: &Registry,
    job: &Job,
) -> std::result::Result<(Value, Option<Snapshot>), Failure> {
    if !job.in_audience {
        return Err(Failure::Skipped("not in selected campaign audience".into()));
    }
    let command = job.command();
    let mut variables = command.event.clone();
    let mut email = None;
    let mut snapshot = None;
    if let Some(key) = &job.step.template {
        let row = storage
            .connection()
            .query_one_raw(sql(
                "SELECT version,definition,compiled FROM clickman_message_templates
                 WHERE project_id=$1 AND key=$2 ORDER BY version DESC LIMIT 1",
                vec![job.project.into(), key.clone().into()],
            ))
            .await
            .map_err(|e| retry(e.into()))?
            .ok_or_else(|| Failure::Permanent("template missing".into()))?;
        let template: Template =
            serde_json::from_value(row.try_get("", "definition").map_err(|e| retry(e.into()))?)
                .map_err(|_| Failure::Permanent("template invalid".into()))?;
        let mut prior: Option<Value> = None;
        if let Template::Email { stream, .. } = &template {
            let result = storage.connection().query_one_raw(sql("SELECT data FROM clickman_message_deliveries WHERE project_id=$1 AND action_run_id=$2 AND type='email'",vec![job.project.into(),job.id.into()])).await.map_err(|e| retry(e.into()))?;
            prior = result
                .map(|r| r.try_get("", "data"))
                .transpose()
                .map_err(|e| retry(e.into()))?;
            let chosen: crate::mail::Stream = match &prior {
                Some(data) => serde_json::from_value(data["delivery"].clone())
                    .map_err(|_| Failure::Permanent("release stream invalid".into()))?,
                None => crate::mail::stream(storage.connection(), job.project, stream)
                    .await
                    .map_err(retry)?,
            };
            let recipient = if let Some(host) = &registry.mail {
                host.recipient(&command, &chosen).await?
            } else {
                crate::mail::contact(storage, &command, chosen.class).await?
            };
            variables = recipient.variables;
            let address = crate::mail::mailbox(&recipient.address)
                .map_err(|_| Failure::Permanent("invalid delivery address".into()))?;
            email = Some((address, chosen));
        }
        variables = crate::template_context::campaign_fields(
            variables,
            &job.recipient,
            &job.campaign_key,
            &job.step.key,
        );
        let data = if let Some(data) = prior {
            data
        } else {
            let mut data = template
                .delivery(
                    registry,
                    job.project,
                    &variables,
                    row.try_get("", "compiled").map_err(|e| retry(e.into()))?,
                )
                .map_err(|e| Failure::Permanent(e.to_string()))?;
            if let Some((_, route)) = &email {
                data["delivery"] = json!(route);
            }
            data
        };
        snapshot = Some(Snapshot {
            key: key.clone(),
            version: row.try_get("", "version").map_err(|e| retry(e.into()))?,
            channel: template.channel().into(),
            data,
        });
    }
    if let Some(condition) = &job.step.condition
        && variables[condition] != true
    {
        return Err(Failure::Skipped("condition is false or unknown".into()));
    }
    if let (Some((address, route)), Some(snapshot)) = (email, snapshot.as_ref()) {
        let tx = storage
            .connection()
            .begin()
            .await
            .map_err(|e| retry(e.into()))?;
        let changed=tx.execute_raw(sql("UPDATE clickman_campaign_action_runs SET status='sending' WHERE id=$1 AND lease=$2 AND status='running'",vec![job.id.into(),job.lease.into()])).await.map_err(|e|retry(e.into()))?;
        if changed.rows_affected() != 1 {
            return Err(Failure::Skipped("lease expired".into()));
        }
        let id = snapshot.save(&tx, job).await.map_err(retry)?;
        let row = tx
            .query_one_raw(sql(
                "SELECT data FROM clickman_message_deliveries WHERE id=$1",
                vec![id.into()],
            ))
            .await
            .map_err(|e| retry(e.into()))?
            .expect("saved snapshot");
        let data = row.try_get("", "data").map_err(|e| retry(e.into()))?;
        tx.commit().await.map_err(|e| retry(e.into()))?;
        let authorize = async {
            let recipient = if let Some(host) = &registry.mail {
                host.recipient(&command, &route).await?
            } else {
                crate::mail::contact(storage, &command, route.class).await?
            };
            let current = crate::mail::mailbox(&recipient.address)
                .map_err(|_| Failure::Permanent("invalid delivery address".into()))?;
            if !current.eq_ignore_ascii_case(&address)
                || job
                    .step
                    .condition
                    .as_ref()
                    .is_some_and(|key| recipient.variables[key] != true)
            {
                return Err(Failure::Skipped("recipient or condition changed".into()));
            }
            Ok(())
        };
        let message = crate::mail::Outgoing {
            id,
            stream: &route,
            address: &address,
            data: &data,
        };
        let provider = registry
            .adapters
            .deliver(storage, job.project, message, authorize)
            .await?;
        return Ok((json!({"provider_id":provider}), None));
    }
    let result = if let Some(key) = &job.step.action {
        let action = registry
            .action(job.project, key, &job.step.settings)
            .map_err(|e| Failure::Permanent(e.to_string()))?;
        action.execute(&command).await?
    } else {
        Value::Null
    };
    Ok((result, snapshot))
}

/// Runs a bounded batch with no network I/O under a database lock.
pub async fn tick(
    storage: &Storage,
    registry: &Registry,
    project: Uuid,
    now: DateTime<Utc>,
) -> Result<u64> {
    tick_consumer(storage, registry, project, now, false).await
}
pub async fn tick_interactive(
    storage: &Storage,
    registry: &Registry,
    project: Uuid,
    now: DateTime<Utc>,
) -> Result<u64> {
    tick_consumer(storage, registry, project, now, true).await
}
async fn tick_consumer(
    storage: &Storage,
    registry: &Registry,
    project: Uuid,
    now: DateTime<Utc>,
    interactive: bool,
) -> Result<u64> {
    let keys = if interactive {
        registry.interactive_keys(project)
    } else {
        Vec::new()
    };
    for _ in 0..128 {
        if !advance(storage, project).await? {
            break;
        }
    }
    let mut count = 0;
    for _ in 0..64 {
        let Some(job) = lease(storage, project, now, interactive, &keys).await? else {
            break;
        };
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            execute(storage, registry, &job),
        )
        .await;
        let tx = storage.connection().begin().await?;
        let Some(row)=tx.query_one_raw(sql("SELECT status,attempts FROM clickman_campaign_action_runs WHERE id=$1 AND lease=$2 FOR UPDATE",vec![job.id.into(),job.lease.into()])).await? else {continue};
        let sending = row.try_get::<String>("", "status")? == "sending";
        let attempts: i32 = row.try_get("", "attempts")?;
        let outcome = outcome.unwrap_or_else(|_| {
            Err(if sending {
                Failure::Uncertain("email provider timed out".into())
            } else {
                Failure::Retry("action timed out".into())
            })
        });
        let (status, reason, result) = match outcome {
            Ok((result, snapshot)) => {
                if let Some(snapshot) = snapshot {
                    snapshot.save(&tx, &job).await?;
                }
                if sending {
                    let provider = result["provider_id"]
                        .as_str()
                        .ok_or_else(|| invalid("missing provider ID"))?;
                    tx.execute_raw(sql("UPDATE clickman_message_deliveries SET receipts=jsonb_build_object('sent_at',$2::timestamptz) || receipts,provider_id=$3 WHERE action_run_id=$1",vec![job.id.into(),now.into(),provider.into()])).await?;
                }
                ("succeeded", None, result)
            }
            Err(failure) => {
                let (status, reason) = match failure {
                    Failure::Retry(reason) if attempts < 12 => ("pending", reason),
                    Failure::Retry(reason) | Failure::Permanent(reason) => ("failed", reason),
                    Failure::Uncertain(reason) => ("uncertain", reason),
                    Failure::Skipped(reason) => ("skipped", reason),
                };
                (
                    status,
                    Some(reason.chars().take(220).collect::<String>()),
                    Value::Null,
                )
            }
        };
        let next = now + chrono::TimeDelta::seconds((5_i64 << attempts.clamp(0, 9)).min(3600));
        tx.execute_raw(sql("UPDATE clickman_campaign_action_runs SET status=$2,reason=$3,result=$4,next_attempt_at=$5,lease=NULL,lease_until=NULL WHERE id=$1",
            vec![job.id.into(),status.into(),reason.into(),result.into(),next.into()])).await?;
        tx.commit().await?;
        count += 1;
    }
    Ok(count)
}
