//! Project mail streams are stable identities shared by templates and suppression lists.
use crate::{
    actions::{Command, Failure, MailRecipient},
    campaigns::{invalid, valid_key},
    reports,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use clickman_storage::{Result, Storage, sql};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use subtle::ConstantTimeEq;
use uuid::Uuid;
mod postmark;
pub use postmark::Postmark;
pub type Outcome<T> = std::result::Result<T, Failure>;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Marketing,
    Transactional,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Stream {
    pub key: String,
    pub name: String,
    pub class: Class,
    pub adapter: String,
    pub external_id: String,
}
#[derive(Serialize)]
pub struct ProviderStream {
    pub id: String,
    pub name: String,
    pub class: Class,
}

pub(crate) struct Outgoing<'a> {
    pub id: Uuid,
    pub stream: &'a Stream,
    pub address: &'a str,
    pub data: &'a Value,
}

pub struct Receipt<'a> {
    pub stream: &'a str,
    pub at: DateTime<Utc>,
    pub event: EmailEvent<'a>,
}
pub enum EmailEvent<'a> {
    Subscription {
        address: &'a str,
        suppressed: bool,
    },
    Message {
        release: Uuid,
        provider_id: &'a str,
        status: DeliveryStatus,
    },
}
pub enum DeliveryStatus {
    Delivered,
    Bounced,
    Opened,
}
impl DeliveryStatus {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Self::Delivered => "Delivery",
            Self::Bounced => "Bounce",
            Self::Opened => "Open",
        }
    }
}

#[async_trait]
pub trait EmailAdapter: Send + Sync {
    fn key(&self) -> &str;
    fn receipt<'a>(&self, payload: &'a Value) -> Result<Option<Receipt<'a>>>;
    async fn streams(&self, token: &str) -> Outcome<Vec<ProviderStream>>;
    async fn check_recipient(&self, token: &str, stream: &Stream, address: &str) -> Outcome<()>;
    async fn send(
        &self,
        token: &str,
        stream: &Stream,
        release: Uuid,
        address: &str,
        data: &Value,
    ) -> Outcome<String>;
}
#[derive(Clone, Default)]
pub struct ProjectSecrets {
    pub token: Option<String>,
    pub webhook_secret: Option<String>,
}
#[derive(Clone)]
pub struct Adapters {
    providers: BTreeMap<String, Arc<dyn EmailAdapter>>,
    secrets: BTreeMap<(Uuid, String), ProjectSecrets>,
}
impl Default for Adapters {
    fn default() -> Self {
        let mut this = Self {
            providers: BTreeMap::new(),
            secrets: BTreeMap::new(),
        };
        this.register(Arc::new(
            Postmark::new("https://api.postmarkapp.com".parse().expect("Postmark URL"))
                .expect("Postmark client"),
        ));
        this
    }
}
impl Adapters {
    pub fn register(&mut self, adapter: Arc<dyn EmailAdapter>) {
        self.providers.insert(adapter.key().to_owned(), adapter);
    }
    pub fn configure(&mut self, project: Uuid, adapter: &str, secrets: ProjectSecrets) {
        self.secrets.insert((project, adapter.into()), secrets);
    }
    fn adapter(&self, key: &str) -> Result<&dyn EmailAdapter> {
        self.providers
            .get(key)
            .map(AsRef::as_ref)
            .ok_or_else(|| invalid("unknown email adapter"))
    }
    fn supplied(&self, project: Uuid, key: &str) -> Option<&ProjectSecrets> {
        self.secrets.get(&(project, key.to_owned()))
    }
    async fn token(&self, db: &Storage, project: Uuid, key: &str) -> Result<String> {
        self.adapter(key)?;
        if let Some(token) = self.supplied(project, key).and_then(|s| s.token.as_ref()) {
            return Ok(token.clone());
        }
        let row=db.connection().query_one_raw(sql("SELECT id,credential FROM clickman_mail_connections WHERE project_id=$1 AND adapter=$2",vec![project.into(),key.into()])).await?.ok_or_else(||invalid("configure the email connection"))?;
        db.open_mail_secret(
            project,
            row.try_get("", "id")?,
            &row.try_get::<Vec<u8>>("", "credential")?,
        )
    }
    pub async fn save_token(
        &self,
        db: &Storage,
        project: Uuid,
        key: &str,
        token: &str,
    ) -> Result<()> {
        self.adapter(key)?;
        if self
            .supplied(project, key)
            .is_some_and(|s| s.token.is_some())
        {
            return Err(invalid("credential is managed by the environment"));
        }
        if token.trim().is_empty() || token.len() > 1024 || token.chars().any(char::is_control) {
            return Err(invalid("invalid credential"));
        }
        let id = Uuid::new_v4();
        let encrypted = db.seal_mail_secret(project, id, token)?;
        db.connection().execute_raw(sql("INSERT INTO clickman_mail_connections(project_id,adapter,id,credential) VALUES($1,$2,$3,$4) ON CONFLICT(project_id,adapter) DO UPDATE SET id=EXCLUDED.id, credential=EXCLUDED.credential",vec![project.into(),key.into(),id.into(),encrypted.into()])).await?;
        Ok(())
    }
    pub async fn settings(&self, db: &Storage, project: Uuid) -> Result<Value> {
        let mut providers = Vec::new();
        for key in self.providers.keys() {
            let source = if self
                .supplied(project, key)
                .is_some_and(|s| s.token.is_some())
            {
                "environment"
            } else if db
                .connection()
                .query_one_raw(sql(
                    "SELECT 1 FROM clickman_mail_connections WHERE project_id=$1 AND adapter=$2",
                    vec![project.into(), key.clone().into()],
                ))
                .await?
                .is_some()
            {
                "stored"
            } else {
                "missing"
            };
            providers.push(json!({"key":key,"source":source}));
        }
        let streams=db.connection().query_all_raw(sql("SELECT to_jsonb(s)-'project_id' AS data FROM clickman_mail_streams s WHERE project_id=$1 ORDER BY name,key",vec![project.into()])).await?.into_iter().map(|r|r.try_get::<Value>("","data")).collect::<std::result::Result<Vec<_>,_>>()?;
        Ok(json!({"providers":providers,"streams":streams}))
    }
    pub async fn choices(&self, db: &Storage, p: Uuid, key: &str) -> Result<Vec<ProviderStream>> {
        let token = self.token(db, p, key).await?;
        self.adapter(key)?
            .streams(&token)
            .await
            .map_err(|_| invalid("provider stream lookup failed; check the connection"))
    }
    pub async fn bind(&self, db: &Storage, p: Uuid, s: &Stream, seed: bool) -> Result<()> {
        if !valid_key(&s.key)
            || !valid_key(&s.external_id)
            || s.name.trim().is_empty()
            || s.name.len() > 150
        {
            return Err(invalid("invalid stream key or name"));
        }
        self.adapter(&s.adapter)?;
        if !seed
            && !self
                .choices(db, p, &s.adapter)
                .await?
                .iter()
                .any(|c| c.id == s.external_id && c.class == s.class)
        {
            return Err(invalid("provider stream does not match the selected type"));
        }
        let tx = db.connection().begin().await?;
        tx.query_one_raw(sql(
            "SELECT id FROM clickman_projects WHERE id=$1 FOR UPDATE",
            vec![p.into()],
        ))
        .await?
        .ok_or_else(|| invalid("unknown project"))?;
        let class = if s.class == Class::Marketing {
            "marketing"
        } else {
            "transactional"
        };
        if let Some(row) = tx
            .query_one_raw(sql(
                "SELECT class FROM clickman_mail_streams WHERE project_id=$1 AND key=$2",
                vec![p.into(), s.key.clone().into()],
            ))
            .await?
        {
            if seed {
                return Ok(());
            }
            if row.try_get::<String>("", "class")? != class {
                return Err(invalid("an existing stream keeps its message type"));
            }
        }
        let args = vec![
            p.into(),
            s.key.clone().into(),
            s.name.clone().into(),
            class.into(),
            s.adapter.clone().into(),
            s.external_id.clone().into(),
        ];
        tx.execute_raw(sql("INSERT INTO clickman_mail_streams(project_id,key,name,class,adapter,external_id) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(project_id,key) DO UPDATE SET name=EXCLUDED.name,adapter=EXCLUDED.adapter,external_id=EXCLUDED.external_id",args)).await?;
        let matches=tx.query_one_raw(sql("INSERT INTO clickman_mail_bindings(project_id,adapter,external_id,stream) VALUES($1,$2,$3,$4) ON CONFLICT(project_id,adapter,external_id) DO UPDATE SET stream=EXCLUDED.stream WHERE clickman_mail_bindings.stream=EXCLUDED.stream RETURNING stream",vec![p.into(),s.adapter.clone().into(),s.external_id.clone().into(),s.key.clone().into()])).await?;
        if matches.is_none() {
            return Err(invalid("provider stream belongs to another project stream"));
        }
        tx.execute_raw(sql("UPDATE clickman_message_deliveries SET data=jsonb_set(data,'{delivery}',$3) WHERE project_id=$1 AND type='email' AND data->>'stream'=$2 AND NOT data ? 'delivery'",vec![p.into(),s.key.clone().into(),json!(s).into()])).await?;
        tx.commit().await?;
        Ok(())
    }
    pub(crate) async fn deliver(
        &self,
        db: &Storage,
        p: Uuid,
        message: Outgoing<'_>,
        authorize: impl std::future::Future<Output = Outcome<()>>,
    ) -> Outcome<String> {
        let Outgoing {
            id,
            stream,
            address,
            data,
        } = message;
        let check_suppression = async || {
            let blocked = db.connection().query_one_raw(sql(
                "SELECT 1 FROM clickman_mail_suppressions WHERE project_id=$1 AND stream=$2 AND address_hash=sha256(convert_to(lower($3),'UTF8')) AND suppressed",
                vec![p.into(), stream.key.clone().into(), address.into()],
            )).await.map_err(|_| Failure::Retry("suppression check unavailable".into()))?.is_some();
            if blocked {
                return Err(Failure::Skipped("suppressed in this stream".into()));
            }
            Ok(())
        };
        check_suppression().await?;
        let token = self
            .token(db, p, &stream.adapter)
            .await
            .map_err(|_| Failure::Permanent("email credential unavailable".into()))?;
        let adapter = self
            .adapter(&stream.adapter)
            .map_err(|_| Failure::Permanent("email adapter unavailable".into()))?;
        adapter.check_recipient(&token, stream, address).await?;
        // Consent or a local suppression can change during the provider's lookup.
        authorize.await?;
        check_suppression().await?;
        adapter.send(&token, stream, id, address, data).await
    }
    pub async fn receive(
        &self,
        db: &Storage,
        project: Uuid,
        adapter: &str,
        payload: &Value,
    ) -> Result<()> {
        let Some(receipt) = self.adapter(adapter)?.receipt(payload)? else {
            return Ok(());
        };
        let row = db.connection().query_one_raw(sql(
            "SELECT stream FROM clickman_mail_bindings WHERE project_id=$1 AND adapter=$2 AND external_id=$3",
            vec![project.into(), adapter.into(), receipt.stream.into()],
        )).await?.ok_or_else(|| invalid("unknown provider stream"))?;
        let key: String = row.try_get("", "stream")?;
        match receipt.event {
            EmailEvent::Subscription {
                address,
                suppressed,
            } => {
                set_suppression(db, project, &key, address, receipt.at, suppressed).await?;
            }
            EmailEvent::Message {
                release,
                provider_id,
                status,
            } => {
                let matches = db.connection().query_one_raw(sql(
                    "SELECT 1 FROM clickman_message_deliveries WHERE project_id=$1 AND id=$2
                       AND data->>'stream'=$3 AND data->'delivery'->>'adapter'=$4 AND data->'delivery'->>'external_id'=$5",
                    vec![project.into(), release.into(), key.into(), adapter.into(), receipt.stream.into()],
                )).await?.is_some();
                if matches {
                    reports::mail_receipt(
                        db,
                        project,
                        release,
                        provider_id,
                        status.as_str(),
                        receipt.at,
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }
    pub fn verify_hook(&self, p: Uuid, key: &str, value: &[u8]) -> bool {
        self.supplied(p, key)
            .and_then(|s| s.webhook_secret.as_ref())
            .is_some_and(|secret| !secret.is_empty() && bool::from(secret.as_bytes().ct_eq(value)))
    }
}
pub async fn stream(db: &impl ConnectionTrait, p: Uuid, key: &str) -> Result<Stream> {
    let r=db.query_one_raw(sql("SELECT to_jsonb(s)-'project_id' AS data FROM clickman_mail_streams s WHERE project_id=$1 AND key=$2",vec![p.into(),key.into()])).await?.ok_or_else(||invalid("choose a configured email stream"))?;
    serde_json::from_value(r.try_get("", "data")?).map_err(invalid)
}
pub(crate) fn mailbox(address: &str) -> Result<String> {
    if address.contains(['\r', '\n']) {
        return Err(invalid("enter one valid email address"));
    }
    address
        .trim()
        .parse::<email_address::EmailAddress>()
        .map(|a| a.email().to_owned())
        .map_err(|_| invalid("enter one valid email address"))
}

pub async fn save_contact(
    db: &Storage,
    p: Uuid,
    id: &str,
    address: &str,
    marketing: bool,
) -> Result<()> {
    let address = mailbox(address)?;
    if id.trim().is_empty() || id.len() > 512 {
        return Err(invalid("invalid private contact"));
    }
    db.connection().execute_raw(sql("INSERT INTO clickman_mail_contacts(project_id,recipient,address,marketing) VALUES($1,$2,$3,$4) ON CONFLICT(project_id,recipient) DO UPDATE SET address=EXCLUDED.address,marketing=EXCLUDED.marketing",vec![p.into(),id.into(),address.into(),marketing.into()])).await?;
    Ok(())
}
pub(crate) async fn test_recipient(
    db: &impl ConnectionTrait,
    registry: &crate::actions::Registry,
    project: Uuid,
    address: &str,
) -> Result<Option<crate::actions::TestRecipient>> {
    if let Some(host) = &registry.mail {
        return host.test_recipient(project, address).await;
    }
    let rows = db.query_all_raw(sql(
        "SELECT recipient,marketing FROM clickman_mail_contacts WHERE project_id=$1 AND lower(address)=lower($2) LIMIT 2",
        vec![project.into(),address.into()],
    )).await?;
    match rows.as_slice() {
        [] => Ok(None),
        [r] => Ok(Some(crate::actions::TestRecipient {
            id: r.try_get("", "recipient")?,
            marketing: r.try_get("", "marketing")?,
        })),
        _ => Err(invalid("this email belongs to multiple project recipients")),
    }
}
pub(crate) async fn contact(db: &Storage, c: &Command<'_>, class: Class) -> Outcome<MailRecipient> {
    let row=db.connection().query_one_raw(sql("SELECT address,marketing FROM clickman_mail_contacts WHERE project_id=$1 AND recipient=$2",vec![c.project.into(),c.recipient.into()])).await.map_err(|_|Failure::Retry("contact lookup unavailable".into()))?.ok_or_else(||Failure::Skipped("no private delivery address".into()))?;
    if class == Class::Marketing
        && !row
            .try_get::<bool>("", "marketing")
            .map_err(|_| Failure::Retry("consent unavailable".into()))?
    {
        return Err(Failure::Skipped("marketing consent required".into()));
    }
    Ok(MailRecipient {
        address: row
            .try_get("", "address")
            .map_err(|_| Failure::Retry("address unavailable".into()))?,
        variables: c.event.clone(),
    })
}

pub async fn set_suppression(
    db: &Storage,
    p: Uuid,
    key: &str,
    address: &str,
    changed: DateTime<Utc>,
    suppressed: bool,
) -> Result<()> {
    let address = mailbox(address)?;
    db.connection().execute_raw(sql("INSERT INTO clickman_mail_suppressions(project_id,stream,address_hash,changed_at,suppressed) VALUES($1,$2,sha256(convert_to(lower($3),'UTF8')),$4,$5) ON CONFLICT(project_id,stream,address_hash) DO UPDATE SET suppressed=EXCLUDED.suppressed,changed_at=EXCLUDED.changed_at WHERE clickman_mail_suppressions.changed_at<EXCLUDED.changed_at",vec![p.into(),key.into(),address.into(),changed.into(),suppressed.into()])).await?;
    Ok(())
}
