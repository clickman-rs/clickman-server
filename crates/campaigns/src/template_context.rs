//! Campaign rendering exposes opaque account/campaign identifiers, segment entry
//! fields on segment triggers, and the host's declared variables on host email.
use crate::{
    actions::Registry,
    campaigns::{Step, invalid},
    template_syntax,
    templates::Template,
};
use clickman_storage::{Result, sql};
use sea_orm::{ConnectionTrait, DatabaseTransaction};
use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) fn campaign_fields(
    mut values: Value,
    account: &str,
    campaign: &str,
    step: &str,
) -> Value {
    values["externalId"] = json!(account);
    values["campaign"] = json!(campaign);
    values["step"] = json!(step);
    values
}

pub(crate) fn sample(registry: &Registry, email: bool, segment: bool) -> Value {
    let values = if email && let Some(host) = &registry.mail {
        host.sample()
    } else if segment {
        json!({"id":"entry","type":"segment.entered","projectId":"project",
            "segment":{"id":"segment","key":"segment","name":"Segment","revision":1},
            "enteredAt":"2026-01-01T00:00:00Z","qualifiedAt":"2026-01-01T00:00:00Z","ordinal":1})
    } else {
        json!({})
    };
    campaign_fields(values, "sample-account", "sample-campaign", "sample-step")
}

fn check(registry: &Registry, template: &Template, key: &str, segment: bool) -> Result<()> {
    let values = sample(
        registry,
        matches!(template, Template::Email { .. }),
        segment,
    );
    let globals = liquid::to_object(&values).map_err(invalid)?;
    let fields = match template {
        Template::Email {
            subject,
            text,
            html,
            ..
        } => [
            Some(subject.as_str()),
            Some(text.as_str()),
            html.as_deref(),
            None,
        ],
        Template::InApp {
            title,
            text,
            html,
            button,
            ..
        } => [
            title.as_deref(),
            Some(text.as_str()),
            html.as_deref(),
            button.as_ref().map(|b| b.label.as_str()),
        ],
    };
    for field in fields.into_iter().flatten() {
        template_syntax::check_variables(field, &globals).map_err(|err| {
            let names = values.as_object().expect("campaign variables").keys().map(String::as_str).collect::<Vec<_>>().join(", ");
            invalid(format!("Template '{key}' cannot run on this campaign trigger. Available variables: {names}. {err}"))
        })?;
    }
    Ok(())
}

pub(crate) async fn check_action(
    tx: &DatabaseTransaction,
    project: Uuid,
    registry: &Registry,
    trigger: &str,
    key: &str,
    channel: Option<&str>,
) -> Result<()> {
    let row = tx.query_one_raw(sql(
        "SELECT definition FROM clickman_message_templates WHERE project_id=$1 AND key=$2 ORDER BY version DESC LIMIT 1",
        vec![project.into(),key.into()],
    )).await?.ok_or_else(|| invalid("unknown message template"))?;
    let template: Template =
        serde_json::from_value(row.try_get("", "definition")?).map_err(invalid)?;
    if channel.is_some_and(|channel| channel != template.channel()) {
        return Err(invalid("template channel does not match this action"));
    }
    check(registry, &template, key, trigger.starts_with("segment:"))
}

pub(crate) async fn check_definition(
    tx: &DatabaseTransaction,
    project: Uuid,
    registry: &Registry,
    definition: &Value,
) -> Result<()> {
    let entry = definition["entry_trigger"]
        .as_str()
        .ok_or_else(|| invalid("invalid campaign trigger"))?;
    let steps: Vec<Step> = serde_json::from_value(definition["steps"].clone()).map_err(invalid)?;
    for step in steps {
        let trigger = if step.trigger == "entry" {
            entry
        } else {
            &step.trigger
        };
        for action in step.action_list() {
            if let Some(key) = action.template {
                check_action(
                    tx,
                    project,
                    registry,
                    trigger,
                    &key,
                    action.channel.as_deref(),
                )
                .await?;
            }
        }
    }
    Ok(())
}

pub(crate) async fn check_template_edit(
    tx: &DatabaseTransaction,
    project: Uuid,
    registry: &Registry,
    key: &str,
    template: &Template,
) -> Result<()> {
    let mut event_error = check(registry, template, key, false).err();
    let mut segment_error = check(registry, template, key, true).err();
    if event_error.is_none() && segment_error.is_none() {
        return Ok(());
    }
    // A delayed job keeps its original action even if its campaign step is edited.
    // Email retries with a saved delivery already use that immutable snapshot.
    let uses = tx.query_all_raw(sql(
        "SELECT left(CASE WHEN s->>'trigger'='entry' THEN c.definition->>'entry_trigger' ELSE s->>'trigger' END,8)='segment:' AS segment
         FROM clickman_campaigns c CROSS JOIN LATERAL jsonb_array_elements(c.definition->'steps') s
         WHERE c.project_id=$1 AND (s->>'template'=$2 OR s->'actions' @> jsonb_build_array(jsonb_build_object('template',$2::text)))
         UNION
         SELECT e.origin='segment' FROM clickman_campaign_action_runs j JOIN clickman_events e ON e.campaign_seq=j.event_seq
         WHERE j.project_id=$1 AND j.definition->>'template'=$2 AND j.status IN ('pending','running')
           AND NOT EXISTS (SELECT FROM clickman_message_deliveries d WHERE d.project_id=j.project_id AND d.action_run_id=j.id AND d.type='email')",
        vec![project.into(),key.into()],
    )).await?;
    for usage in uses {
        let error = if usage.try_get("", "segment")? {
            segment_error.take()
        } else {
            event_error.take()
        };
        if let Some(error) = error {
            return Err(error);
        }
    }
    Ok(())
}
