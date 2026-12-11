use crate::actions::Registry;
use chrono::{DateTime, Utc};
use clickman_storage::{Error, Result, Storage, sql};
use sea_orm::{ConnectionTrait, DatabaseTransaction, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use uuid::Uuid;

pub(crate) fn invalid(message: impl std::fmt::Display) -> Error {
    Error::Invalid(message.to_string())
}
pub(crate) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 100
        && key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Campaign {
    pub key: String,
    pub name: String,
    pub entry_trigger: String,
    #[serde(default)]
    pub first_occurrence: bool,
    /// A prior confirmed event must establish history coverage before admission.
    #[serde(default)]
    pub eligible_after: Vec<String>,
    pub maximum: Option<i32>,
    pub audience_campaign: Option<String>,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub include_history: bool,
    pub steps: Vec<Step>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub key: String,
    pub trigger: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<StepAction>,
    pub requires_action: Option<String>,
    pub action: Option<String>,
    #[serde(default = "settings")]
    pub settings: Value,
    pub template: Option<String>,
    pub requires: Option<String>,
    pub condition: Option<String>,
    #[serde(default)]
    pub delay_seconds: u32,
    #[serde(default = "once")]
    pub frequency: Frequency,
}
/// The configured identity is independent of order, template and transport attempts.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepAction {
    pub id: String,
    pub channel: Option<String>,
    pub action: Option<String>,
    pub template: Option<String>,
    #[serde(default = "settings")]
    pub settings: Value,
    pub after: Option<String>,
}

impl Step {
    pub fn action_list(&self) -> Vec<StepAction> {
        if !self.actions.is_empty() {
            return self.actions.clone();
        }
        let mut actions = Vec::new();
        if let Some(action) = &self.action {
            actions.push(StepAction {
                id: "action".into(),
                channel: None,
                action: Some(action.clone()),
                template: None,
                settings: self.settings.clone(),
                after: None,
            });
        }
        if let Some(template) = &self.template {
            actions.push(StepAction {
                id: "message".into(),
                channel: None,
                action: None,
                template: Some(template.clone()),
                settings: settings(),
                after: self.action.as_ref().map(|_| "action".into()),
            });
        }
        actions
    }
}

fn settings() -> Value {
    json!({})
}
fn once() -> Frequency {
    Frequency::Once
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    Once,
    EachEntry,
    UpTo(u32),
}
impl Frequency {
    fn limit(&self) -> Option<u32> {
        match self {
            Self::Once => Some(1),
            Self::EachEntry => None,
            Self::UpTo(n) => Some(*n),
        }
    }
}

async fn trigger(
    tx: &DatabaseTransaction,
    registry: &Registry,
    project: Uuid,
    value: &str,
) -> Result<()> {
    if let Some(event) = value.strip_prefix("host:")
        && registry.events(project).contains_key(event)
    {
        return Ok(());
    }
    if let Some(event) = value.strip_prefix("event:")
        && !event.trim().is_empty()
        && event.chars().count() <= 200
        && !event.chars().any(char::is_control)
    {
        return Ok(());
    }
    if let Some(id) = value
        .strip_prefix("segment:")
        .and_then(|s| Uuid::parse_str(s).ok())
        && tx
            .query_one_raw(sql(
                "SELECT id FROM clickman_segments WHERE project_id=$1 AND id=$2",
                vec![project.into(), id.into()],
            ))
            .await?
            .is_some()
    {
        return Ok(());
    }
    Err(invalid(
        "choose an event or a saved segment in this project",
    ))
}

/// Saves one operator definition. Seed mode fills missing definitions only.
pub async fn save(
    storage: &Storage,
    registry: &Registry,
    project: Uuid,
    c: &Campaign,
    seed: bool,
    now: DateTime<Utc>,
) -> Result<Uuid> {
    let tx = storage.connection().begin().await?;
    tx.query_one_raw(sql(
        "SELECT id FROM clickman_projects WHERE id=$1 FOR UPDATE",
        vec![project.into()],
    ))
    .await?
    .ok_or_else(|| invalid("project not found"))?;
    let existing=tx.query_one_raw(sql("SELECT id,occupied,state,definition->>'entry_trigger' AS entry_trigger FROM clickman_campaigns WHERE project_id=$1 AND key=$2 FOR UPDATE",vec![project.into(),c.key.clone().into()])).await?;
    let mut id = Uuid::now_v7();
    if let Some(row) = existing {
        id = row.try_get("", "id")?;
        if seed {
            return Ok(id);
        }
        let occupied: i32 = row.try_get("", "occupied")?;
        if c.maximum.is_some_and(|n| n < occupied) {
            return Err(invalid("limit below occupied seats"));
        }
        if row.try_get::<String>("", "state")? != "draft"
            && row.try_get::<String>("", "entry_trigger")? != c.entry_trigger
        {
            return Err(invalid("entry trigger is fixed after activation"));
        }
    }
    if !valid_key(&c.key)
        || c.name.trim().is_empty()
        || c.name.len() > 150
        || c.maximum.is_some_and(|n| n <= 0)
        || c.starts_at.zip(c.ends_at).is_some_and(|(a, b)| a >= b)
        || !(1..=64).contains(&c.steps.len())
    {
        return Err(invalid(
            "invalid campaign name, key, window, limit or step count",
        ));
    }
    trigger(&tx, registry, project, &c.entry_trigger).await?;
    for prior in &c.eligible_after {
        trigger(&tx, registry, project, prior).await?;
        if !prior.starts_with("host:") {
            return Err(invalid("choose a confirmed event for history coverage"));
        }
    }
    if let Some(audience) = &c.audience_campaign
        && (audience == &c.key
            || tx
                .query_one_raw(sql(
                    "SELECT id FROM clickman_campaigns WHERE project_id=$1 AND key=$2",
                    vec![project.into(), audience.clone().into()],
                ))
                .await?
                .is_none())
    {
        return Err(invalid(
            "choose a different audience campaign in this project",
        ));
    }
    let mut keys = BTreeSet::new();
    for step in &c.steps {
        if !valid_key(&step.key)
            || keys.contains(&step.key)
            || step.requires.as_ref().is_some_and(|s| !keys.contains(s))
            || step.frequency.limit() == Some(0)
            || step.delay_seconds > 31_536_000
            || step.condition.as_ref().is_some_and(|k| !valid_key(k))
        {
            return Err(invalid(
                "invalid step key, order, delay, condition or frequency",
            ));
        }
        keys.insert(step.key.clone());
        if step.trigger != "entry" {
            trigger(&tx, registry, project, &step.trigger).await?;
        }
        let actions = step.action_list();
        if actions.is_empty()
            || actions.len() > 32
            || (!step.actions.is_empty() && (step.action.is_some() || step.template.is_some()))
        {
            return Err(invalid("choose between one and 32 actions"));
        }
        if let Some(target) = &step.requires_action
            && !c.steps.iter().any(|p| {
                step.requires.as_ref() == Some(&p.key)
                    && p.action_list().iter().any(|a| a.id == *target)
            })
        {
            return Err(invalid("unknown prerequisite action"));
        }
        let mut seen = BTreeSet::new();
        for item in actions {
            if !valid_key(&item.id)
                || item.after.as_ref().is_some_and(|id| !seen.contains(id))
                || !seen.insert(item.id)
                || item.action.is_some() == item.template.is_some()
                || (item.action.is_some() && item.channel.is_some())
            {
                return Err(invalid(
                    "choose one action or template and a preceding dependency",
                ));
            }
            if let Some(key) = &item.action {
                let action = registry.action(project, key, &item.settings)?;
                if action.descriptor().trusted_only
                    && (!c.entry_trigger.starts_with("host:")
                        || !(step.trigger == "entry" || step.trigger.starts_with("host:")))
                {
                    return Err(invalid("this action requires confirmed host events"));
                }
            }
            if let Some(key) = &item.template {
                let trigger = if step.trigger == "entry" {
                    &c.entry_trigger
                } else {
                    &step.trigger
                };
                crate::template_context::check_action(
                    &tx,
                    project,
                    registry,
                    trigger,
                    key,
                    item.channel.as_deref(),
                )
                .await?;
            }
        }
    }
    let definition = json!({
        "entry_trigger": c.entry_trigger, "first_occurrence": c.first_occurrence,
        "eligible_after": c.eligible_after, "audience_campaign": c.audience_campaign,
        "starts_at": c.starts_at, "ends_at": c.ends_at, "include_history": c.include_history,
        "steps": c.steps
    });
    tx.execute_raw(sql("INSERT INTO clickman_campaigns(id,project_id,key,name,definition,maximum,created_at,updated_at)
        VALUES($1,$2,$3,$4,$5,$6,$7,$7) ON CONFLICT(project_id,key) DO UPDATE
        SET name=excluded.name,definition=excluded.definition,maximum=excluded.maximum,updated_at=excluded.updated_at",
        vec![id.into(),project.into(),c.key.clone().into(),c.name.clone().into(),definition.into(),c.maximum.into(),now.into()])).await?;
    tx.commit().await?;
    Ok(id)
}

/// Re-check stored templates against the installed host before every activation.
pub async fn set_state(
    storage: &Storage,
    registry: &Registry,
    project: Uuid,
    id: Uuid,
    state: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    if !["active", "paused", "closed"].contains(&state) {
        return Err(invalid("invalid campaign state"));
    }
    let tx = storage.connection().begin().await?;
    if state == "active" {
        // Template edits and campaign saves take this project row exclusively.
        tx.query_one_raw(sql(
            "SELECT id FROM clickman_projects WHERE id=$1 FOR SHARE",
            vec![project.into()],
        ))
        .await?
        .ok_or_else(|| invalid("project not found"))?;
    }
    let row=tx.query_one_raw(sql("UPDATE clickman_campaigns SET state=$3,updated_at=$4,activated_at=COALESCE(activated_at,$4),closed_at=CASE $3 WHEN 'closed' THEN COALESCE(closed_at,$4) WHEN 'active' THEN NULL ELSE closed_at END
        WHERE project_id=$1 AND id=$2 AND (state<>'draft' OR $3='active') RETURNING definition",
        vec![project.into(),id.into(),state.into(),now.into()])).await?.ok_or_else(||invalid("campaign missing or not yet activated"))?;
    if state != "active" {
        tx.commit().await?;
        return Ok(());
    }
    let definition: Value = row.try_get("", "definition")?;
    crate::template_context::check_definition(&tx, project, registry, &definition).await?;
    if definition["include_history"] == true {
        let entry = definition["entry_trigger"]
            .as_str()
            .ok_or_else(|| invalid("invalid campaign trigger"))?;
        if let Some(segment) = entry
            .strip_prefix("segment:")
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            tx.execute_raw(sql("INSERT INTO clickman_events(project_id,origin,message_id,external_id,event,occurred_at,source,properties,context)
                SELECT project_id,'segment',id,payload->>'externalId',segment_id::text,created_at,'segment',payload,'{}'
                FROM clickman_segment_entries WHERE project_id=$1 AND segment_id=$2 AND published
                ORDER BY created_at,id ON CONFLICT DO NOTHING",vec![project.into(),segment.into()])).await?;
        }
        tx.execute_raw(sql("WITH history AS MATERIALIZED (
            SELECT origin,message_id,campaign_seq FROM clickman_events WHERE project_id=$1 AND origin||':'||event=$2 AND external_id<>'*'
            ORDER BY occurred_at,message_id
        ), queued AS MATERIALIZED (SELECT origin,message_id,COALESCE(campaign_seq,nextval('clickman_event_order')) AS seq FROM history)
        UPDATE clickman_events e SET campaign_seq=q.seq,campaign_pending=true FROM queued q
        WHERE e.project_id=$1 AND e.origin=q.origin AND e.message_id=q.message_id",vec![project.into(),entry.into()])).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Durable, authenticated host ingress. Public batch/identify routes never call this.
pub async fn host_event(
    storage: &Storage,
    project: Uuid,
    id: Uuid,
    recipient: &str,
    name: &str,
    at: DateTime<Utc>,
) -> Result<()> {
    if !valid_key(name) || recipient.is_empty() || recipient == "*" || recipient.len() > 256 {
        return Err(invalid("invalid confirmed event"));
    }
    let tx = storage.connection().begin().await?;
    // The statement trigger orders only receipts consumed by campaigns.
    tx.query_one_raw(sql(
        "SELECT id FROM clickman_projects WHERE id=$1 FOR SHARE",
        vec![project.into()],
    ))
    .await?
    .ok_or_else(|| invalid("project not found"))?;
    tx.execute_raw(sql(
        "INSERT INTO clickman_events(project_id,origin,message_id,external_id,event,occurred_at,source,properties,context)
        VALUES($1,'host',$2,$3,$4,$5,'host','{}','{}') ON CONFLICT DO NOTHING",
        vec![
            project.into(),
            id.into(),
            recipient.into(),
            name.into(),
            at.into(),
        ],
    ))
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Look up a confirmed receipt independently of analytics retention and active campaigns.
pub async fn has_host_event(
    storage: &Storage,
    project: Uuid,
    recipient: &str,
    event: &str,
) -> Result<bool> {
    Ok(storage.connection().query_one_raw(sql("SELECT 1 FROM clickman_events WHERE project_id=$1 AND external_id=$2 AND origin||':'||event=('host:'||$3) LIMIT 1",
        vec![project.into(),recipient.into(),event.into()])).await?.is_some())
}

async fn schedule(
    tx: &DatabaseTransaction,
    project: Uuid,
    campaign: Uuid,
    recipient: &str,
    step: &Step,
    event: i64,
    at: DateTime<Utc>,
) -> Result<()> {
    let due = at + chrono::TimeDelta::seconds(i64::from(step.delay_seconds));
    // advance() holds the campaign row lock for admission and all jobs of one occurrence.
    let row = tx
        .query_one_raw(sql(
            "SELECT COALESCE(max(ordinal),0) AS last,
        COALESCE(bool_or(event_seq=$5),false) AS repeated FROM clickman_campaign_action_runs
        WHERE project_id=$1 AND campaign_id=$2 AND recipient=$3 AND step=$4",
            vec![
                project.into(),
                campaign.into(),
                recipient.into(),
                step.key.clone().into(),
                event.into(),
            ],
        ))
        .await?
        .expect("aggregate");
    let last: i32 = row.try_get("", "last")?;
    if row.try_get::<bool>("", "repeated")?
        || step
            .frequency
            .limit()
            .is_some_and(|n| i64::from(last) >= i64::from(n))
    {
        return Ok(());
    }
    let mut ids = std::collections::BTreeMap::new();
    for item in step.action_list() {
        let id = Uuid::new_v4();
        let depends = item
            .after
            .as_ref()
            .map(|key| {
                ids.get(key)
                    .copied()
                    .ok_or_else(|| invalid("unknown action dependency"))
            })
            .transpose()?;
        let mut job = step.clone();
        job.actions.clear();
        job.action = item.action;
        job.template = item.template;
        job.settings = item.settings;
        ids.insert(item.id.clone(), id);
        tx.execute_raw(sql("INSERT INTO clickman_campaign_action_runs(id,project_id,campaign_id,recipient,step,event_seq,ordinal,definition,due_at,next_attempt_at,created_at,action_key,depends_on)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$9,$10,$11,$12)",
            vec![id.into(),project.into(),campaign.into(),recipient.into(),step.key.clone().into(),event.into(),(last+1).into(),
            serde_json::to_value(job).map_err(invalid)?.into(),due.into(),at.into(),item.id.into(),depends.into()])).await?;
    }
    Ok(())
}

/// One ordered project queue. Lock the front record without SKIP LOCKED: a
/// competing worker may not award the last seat ahead of an earlier candidate.
pub async fn advance(storage: &Storage, project: Uuid) -> Result<bool> {
    let tx = storage.connection().begin().await?;
    let Some(event)=tx.query_one_raw(sql("SELECT origin||':'||event AS trigger,external_id AS recipient,occurred_at,campaign_seq FROM clickman_events WHERE project_id=$1 AND campaign_pending ORDER BY campaign_seq LIMIT 1 FOR UPDATE",vec![project.into()])).await? else{return Ok(false)};
    let name: String = event.try_get("", "trigger")?;
    let recipient: String = event.try_get("", "recipient")?;
    let at: DateTime<Utc> = event.try_get("", "occurred_at")?;
    let event_seq: i64 = event.try_get("", "campaign_seq")?;
    let campaigns=tx.query_all_raw(sql("SELECT c.*, c.definition || jsonb_build_object('key',c.key,'name',c.name,'maximum',c.maximum) AS config FROM clickman_campaigns c WHERE project_id=$1 AND state<>'draft' AND
      clickman_campaign_uses(c.definition,$2)
      ORDER BY c.id FOR UPDATE",vec![project.into(),name.clone().into()])).await?;
    for row in campaigns {
        let id: Uuid = row.try_get("", "id")?;
        let config: Campaign =
            serde_json::from_value(row.try_get("", "config")?).map_err(invalid)?;
        let entry = &config.entry_trigger;
        let member=tx.query_one_raw(sql("SELECT joined_at FROM clickman_campaign_members WHERE project_id=$1 AND campaign_id=$2 AND recipient=$3",
            vec![project.into(),id.into(),recipient.clone().into()])).await?;
        let mut just_joined = false;
        if let Some(member) = member {
            if at < member.try_get::<DateTime<Utc>>("", "joined_at")? {
                continue;
            }
        } else {
            let limit: Option<i32> = row.try_get("", "maximum")?;
            let occupied: i32 = row.try_get("", "occupied")?;
            if &name != entry
                || row
                    .try_get::<Option<DateTime<Utc>>>("", "closed_at")?
                    .is_some_and(|closed| at >= closed)
                || (row.try_get::<String>("", "state")? == "closed"
                    && row
                        .try_get::<Option<DateTime<Utc>>>("", "closed_at")?
                        .is_none())
                || limit.is_some_and(|n| n <= occupied)
                || config.starts_at.is_some_and(|t| at < t)
                || config.ends_at.is_some_and(|t| at >= t)
                || (!config.include_history
                    && row
                        .try_get::<Option<DateTime<Utc>>>("", "activated_at")?
                        .is_some_and(|t| at < t))
            {
                continue;
            }
            if config.first_occurrence || !config.eligible_after.is_empty() {
                let eligible = tx.query_one_raw(sql("SELECT 1 WHERE
                  (NOT $6 OR NOT EXISTS(SELECT FROM clickman_events WHERE project_id=$1 AND external_id=$2 AND origin||':'||event=$3
                    AND (occurred_at,COALESCE(campaign_seq,0)) < ($4,$5))) AND
                  (cardinality($7::text[])=0 OR EXISTS(SELECT FROM clickman_events WHERE project_id=$1 AND external_id=$2
                    AND origin||':'||event=ANY($7) AND occurred_at<=$4))",
                  vec![project.into(),recipient.clone().into(),name.clone().into(),at.into(),event_seq.into(),config.first_occurrence.into(),config.eligible_after.into()])).await?;
                if eligible.is_none() {
                    continue;
                }
            }
            tx.execute_raw(sql("INSERT INTO clickman_campaign_members(project_id,campaign_id,recipient,joined_at) VALUES($1,$2,$3,$4)",vec![project.into(),id.into(),recipient.clone().into(),at.into()])).await?;
            tx.execute_raw(sql(
                "UPDATE clickman_campaigns SET occupied=occupied+1 WHERE id=$1",
                vec![id.into()],
            ))
            .await?;
            just_joined = true;
        }
        for step in config.steps {
            if step.trigger == name || (step.trigger == "entry" && &name == entry) {
                schedule(&tx, project, id, &recipient, &step, event_seq, at).await?;
            } else if just_joined {
                // A later turn can reach the outbox before the sign-in does.
                for prior in tx.query_all_raw(sql("SELECT campaign_seq,occurred_at FROM clickman_events WHERE project_id=$1 AND external_id=$2 AND origin||':'||event=$3 AND occurred_at >= $4 AND campaign_seq IS NOT NULL AND NOT campaign_pending ORDER BY occurred_at,campaign_seq",
                    vec![project.into(),recipient.clone().into(),step.trigger.clone().into(),at.into()])).await? {
                    schedule(&tx,project,id,&recipient,&step,prior.try_get("","campaign_seq")?,prior.try_get("","occurred_at")?).await?;
                }
            }
        }
    }
    tx.execute_raw(sql(
        "UPDATE clickman_events SET campaign_pending=false WHERE campaign_seq=$1",
        vec![event_seq.into()],
    ))
    .await?;
    tx.commit().await?;
    Ok(true)
}
