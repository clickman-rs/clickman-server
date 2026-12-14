use async_trait::async_trait;
use chrono::{DateTime, Utc};
use clickman_destinations::{WebhookConfig, WebhookSender};
use clickman_storage::{Error, Result, Webhook};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use uuid::Uuid;

#[derive(Clone, Serialize)]
pub struct Descriptor {
    pub key: String,
    pub name: String,
    pub schema: Value,
    /// Requires an entry and step trigger authenticated by the embedding host.
    pub trusted_only: bool,
}

pub struct Command<'a> {
    pub project: Uuid,
    pub campaign: Uuid,
    pub campaign_key: &'a str,
    pub step: &'a str,
    pub recipient: &'a str,
    pub id: Uuid,
    pub settings: &'a Value,
    pub event: &'a Value,
    pub now: DateTime<Utc>,
}

/// Only operator-safe reasons belong in execution history.
#[derive(Debug)]
pub enum Failure {
    Retry(String),
    Permanent(String),
    Skipped(String),
    Uncertain(String),
}

#[async_trait]
pub trait Action: Send + Sync {
    fn descriptor(&self) -> Descriptor;
    /// Short, user-visible actions can also run on the reserved interactive consumer.
    fn interactive(&self) -> bool {
        false
    }
    fn available(&self, _project: Uuid) -> bool {
        true
    }
    fn validate(&self, _project: Uuid, _settings: &Value) -> Result<()> {
        Ok(())
    }
    async fn execute(&self, command: &Command<'_>) -> std::result::Result<Value, Failure>;
}

/// The host resolves private account data only when a due email needs it.
/// An address is never included in operator-visible release snapshots.
pub struct MailRecipient {
    pub address: String,
    pub variables: Value,
}
/// Private, project-scoped identity for an operator test addressed by email.
pub struct TestRecipient {
    pub id: String,
    pub marketing: bool,
}
#[async_trait]
pub trait MailChannel: Send + Sync {
    fn allows_sender(&self, project: Uuid, address: &str) -> bool;
    fn sample(&self) -> Value;
    async fn test_recipient(
        &self,
        _project: Uuid,
        _address: &str,
    ) -> Result<Option<TestRecipient>> {
        Err(Error::Invalid(
            "test recipient lookup is unavailable for this host".into(),
        ))
    }
    async fn recipient(
        &self,
        command: &Command<'_>,
        stream: &crate::mail::Stream,
    ) -> std::result::Result<MailRecipient, Failure>;
}

#[derive(Clone)]
pub struct Registry {
    actions: BTreeMap<String, (Arc<dyn Action>, Arc<jsonschema::Validator>)>,
    pub adapters: crate::mail::Adapters,
    pub mail: Option<Arc<dyn MailChannel>>,
    /// Default catalog for hosts that use the same events in every project.
    pub host_events: BTreeMap<String, String>,
    project_events: BTreeMap<Uuid, BTreeMap<String, String>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::new(WebhookSender::default())
    }
}
impl Registry {
    pub fn set_project_events(&mut self, project: Uuid, events: BTreeMap<String, String>) {
        self.project_events.insert(project, events);
    }
    pub fn events(&self, project: Uuid) -> &BTreeMap<String, String> {
        self.project_events
            .get(&project)
            .unwrap_or(&self.host_events)
    }
    pub fn template_sample(&self) -> Value {
        crate::template_context::sample(self, true, false)
    }
    pub fn in_app_sample(&self) -> Value {
        crate::template_context::sample(self, false, false)
    }
    pub fn segment_sample(&self, email: bool) -> Value {
        crate::template_context::sample(self, email, true)
    }
    pub fn new(sender: WebhookSender) -> Self {
        let mut registry = Self {
            actions: BTreeMap::new(),
            adapters: crate::mail::Adapters::default(),
            mail: None,
            host_events: BTreeMap::new(),
            project_events: BTreeMap::new(),
        };
        for key in ["webhook", "zapier"] {
            registry
                .register(Arc::new(Hook {
                    sender: sender.clone(),
                    key,
                }))
                .expect("built-in webhook schema");
        }
        registry
    }
    pub fn replace_webhook_sender(&mut self, sender: WebhookSender) {
        for key in ["webhook", "zapier"] {
            if let Some((action, _)) = self.actions.get_mut(key) {
                *action = Arc::new(Hook {
                    sender: sender.clone(),
                    key,
                });
            }
        }
    }
    pub fn register(&mut self, action: Arc<dyn Action>) -> Result<()> {
        let descriptor = action.descriptor();
        if !crate::campaigns::valid_key(&descriptor.key)
            || self.actions.contains_key(&descriptor.key)
        {
            return Err(Error::Invalid(
                "action key is invalid or already registered".into(),
            ));
        }
        let validator = jsonschema::validator_for(&descriptor.schema)
            .map_err(|e| Error::Invalid(e.to_string()))?;
        self.actions
            .insert(descriptor.key, (action, Arc::new(validator)));
        Ok(())
    }
    pub(crate) fn interactive_keys(&self, project: Uuid) -> Vec<String> {
        self.actions
            .iter()
            .filter(|(_, (a, _))| a.available(project) && a.interactive())
            .map(|(k, _)| k.clone())
            .collect()
    }
    pub fn catalog(&self, project: Uuid) -> Vec<Descriptor> {
        self.actions
            .values()
            .filter(|(a, _)| a.available(project))
            .map(|(a, _)| a.descriptor())
            .collect()
    }
    pub fn action(&self, project: Uuid, key: &str, settings: &Value) -> Result<&dyn Action> {
        let (action, validator) = self
            .actions
            .get(key)
            .filter(|(a, _)| a.available(project))
            .ok_or_else(|| Error::Invalid(format!("unavailable action: {key}")))?;
        validator.validate(settings).map_err(|e| {
            Error::Invalid(format!("invalid settings at {}: {e}", e.instance_path()))
        })?;
        action.validate(project, settings)?;
        Ok(action.as_ref())
    }
}

struct Hook {
    sender: WebhookSender,
    key: &'static str,
}
#[async_trait]
impl Action for Hook {
    fn descriptor(&self) -> Descriptor {
        Descriptor {
            key: self.key.into(),
            name: if self.key == "webhook" {
                "Webhook"
            } else {
                "Zapier"
            }
            .into(),
            trusted_only: false,
            schema: json!({"type":"object","additionalProperties":false,
                "properties":{"url":{"type":"string","title":"Endpoint URL"},"endpoint_ref":{"type":"string","title":"Endpoint secret reference"},
                    "signing_ref":{"type":"string","title":"Signing secret reference"}},
                "required":["signing_ref"],"oneOf":[{"required":["url"]},{"required":["endpoint_ref"]}]}),
        }
    }
    fn validate(&self, project: Uuid, settings: &Value) -> Result<()> {
        WebhookConfig::parse(project, settings.clone())
            .map(|_| ())
            .map_err(|e| Error::Invalid(e.to_string()))
    }
    async fn execute(&self, cmd: &Command<'_>) -> std::result::Result<Value, Failure> {
        let hook = Webhook {
            id: cmd.id,
            project_id: cmd.project,
            segment_id: cmd.campaign,
            name: self.key.into(),
            kind: self.key.into(),
            config: cmd.settings.clone(),
            enabled: true,
        };
        let mut payload = cmd.event.clone();
        payload["id"] = json!(cmd.id);
        payload["projectId"] = json!(cmd.project);
        payload["externalId"] = json!(cmd.recipient);
        payload["campaignId"] = json!(cmd.campaign);
        payload["step"] = json!(cmd.step);
        match self.sender.deliver(&hook, &payload).await {
            Ok(status @ 200..=299) => Ok(json!({"status":status})),
            Ok(status) => Err(Failure::Retry(format!("receiver returned {status}"))),
            Err(_) => Err(Failure::Retry("webhook delivery failed".into())),
        }
    }
}
