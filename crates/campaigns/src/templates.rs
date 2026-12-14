mod html;

use crate::{
    actions::Registry,
    campaigns::{invalid, valid_key},
    template_syntax::uses_liquid,
};
use chrono::{DateTime, Utc};
use clickman_storage::{Result, Storage, sql};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    io::{self, Write},
    sync::LazyLock,
};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Template {
    Email {
        stream: String,
        from: String,
        reply_to: String,
        subject: String,
        text: String,
        html: Option<String>,
    },
    InApp {
        #[serde(default)]
        presentation: Presentation,
        html: Option<String>,
        title: Option<String>,
        text: String,
        button: Option<Button>,
    },
}
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presentation {
    Modal,
    #[default]
    Notification,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Button {
    pub label: String,
    pub action: ButtonAction,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonAction {
    OpenProject,
    OpenHandbook,
}

const MAX_INPUT_BYTES: usize = 32_000;
const MAX_RENDERED_BYTES: usize = 128 * 1024;
// Bump when preparation rules change, including the HTML sanitizer policy.
const COMPILER_VERSION: u32 = 1;

#[derive(Default)]
struct FieldOutput {
    bytes: Vec<u8>,
    too_large: bool,
}

impl Write for FieldOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_RENDERED_BYTES - self.bytes.len() {
            self.too_large = true;
            return Err(io::Error::other("rendered field is too large"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn render(source: &str, globals: &liquid::Object, html: bool) -> Result<String> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(invalid("template is too large"));
    }
    if !uses_liquid(source) {
        return Ok(source.to_owned());
    }

    // Evaluate conditions against the original values. Escape only interpolated HTML.
    let source = if html && source.contains("{{") {
        Cow::Owned(crate::template_syntax::escaped_outputs(source)?)
    } else {
        Cow::Borrowed(source)
    };
    static PARSER: LazyLock<liquid::Parser> = LazyLock::new(|| {
        liquid::ParserBuilder::new()
            .block(liquid_lib::stdlib::IfBlock)
            .block(liquid_lib::stdlib::UnlessBlock)
            .filter(liquid_lib::stdlib::Escape)
            .build()
            .expect("built-in Liquid language")
    });
    let template = PARSER.parse(&source).map_err(invalid)?;
    let mut output = FieldOutput::default();
    let result = template.render_to(&mut output, globals);
    if output.too_large {
        return Err(invalid("rendered field exceeds 128 KiB"));
    }
    result.map_err(invalid)?;
    String::from_utf8(output.bytes).map_err(invalid)
}
impl Template {
    pub fn channel(&self) -> &'static str {
        match self {
            Self::Email { .. } => "email",
            Self::InApp { .. } => "in_app",
        }
    }

    fn has_static_html(&self) -> bool {
        let (Self::Email { html, .. } | Self::InApp { html, .. }) = self;
        html.as_deref().is_some_and(|source| !uses_liquid(source))
    }

    // Preview returns the draft in an isolated frame. Both actual delivery paths
    // run through this method. The cache belongs to this immutable version only.
    pub(crate) fn delivery(
        &self,
        registry: &Registry,
        project: Uuid,
        variables: &Value,
        compiled: Option<Value>,
    ) -> Result<Value> {
        let mut data = self.render(registry, project, variables)?;
        if let Some(source) = data["html"].as_str() {
            let cached = compiled
                .as_ref()
                .filter(|fields| fields["compiler_version"] == COMPILER_VERSION)
                .and_then(|fields| fields["html"].as_str());
            let body = match cached {
                Some(html) if self.has_static_html() => html.to_owned(),
                _ => html::compile(source, matches!(self, Self::Email { .. }))?,
            };
            data["html"] = if body.trim().is_empty() {
                Value::Null
            } else {
                Value::String(body)
            };
        }
        Ok(data)
    }

    pub fn render(&self, registry: &Registry, project: Uuid, variables: &Value) -> Result<Value> {
        if variables.to_string().len() > MAX_INPUT_BYTES {
            return Err(invalid("template variables are too large"));
        }
        let globals =
            liquid::to_object(variables).map_err(|_| invalid("variables must be an object"))?;
        let required = |s: &str| -> Result<String> {
            let text = render(s, &globals, false)?;
            if text.trim().is_empty() {
                return Err(invalid("rendered text is empty"));
            }
            Ok(text)
        };
        let render_html = |html: &Option<String>| {
            html.as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|s| render(s, &globals, true))
                .transpose()
        };
        match self {
            Self::Email {
                stream,
                from,
                reply_to,
                subject,
                text,
                html,
            } => {
                for address in [from, reply_to] {
                    if address.contains(['\r', '\n'])
                        || !email_address::EmailAddress::is_valid(address)
                    {
                        return Err(invalid("invalid template email address"));
                    }
                }
                if !valid_key(stream) {
                    return Err(invalid("choose an email stream"));
                }
                if registry
                    .mail
                    .as_ref()
                    .is_some_and(|channel| !channel.allows_sender(project, from))
                {
                    return Err(invalid("sender is not registered for this project"));
                }
                let subject = required(subject)?;
                if subject.contains(['\r', '\n']) {
                    return Err(invalid("subject must be one line"));
                }
                let html = render_html(html)?;
                Ok(
                    json!({"stream":stream,"from":from,"reply_to":reply_to,"subject":subject,"text":required(text)?,"html":html}),
                )
            }
            Self::InApp {
                presentation,
                html,
                title,
                text,
                button,
            } => Ok(
                json!({"presentation":presentation,"html":render_html(html)?,"text":required(text)?,
                "title":title.as_ref().filter(|s| !s.trim().is_empty()).map(|s|required(s)).transpose()?,
                "button":button.as_ref().map(|b|Ok::<_,clickman_storage::Error>(json!({"label":required(&b.label)?,"action":b.action}))).transpose()?}),
            ),
        }
    }
}

pub async fn save(
    storage: &Storage,
    registry: &Registry,
    project: Uuid,
    key: &str,
    template: &Template,
    seed: bool,
    now: DateTime<Utc>,
) -> Result<()> {
    let sample = registry.template_sample();
    save_version(
        storage,
        registry,
        project,
        key,
        template,
        (!seed).then_some(&sample),
        now,
    )
    .await
}

/// An operator supplies sample variables for validation. A seed only creates a missing template.
pub async fn save_version(
    storage: &Storage,
    registry: &Registry,
    project: Uuid,
    key: &str,
    template: &Template,
    sample: Option<&Value>,
    now: DateTime<Utc>,
) -> Result<()> {
    if !valid_key(key) {
        return Err(invalid("invalid template key"));
    }
    let tx = storage.connection().begin().await?;
    tx.query_one_raw(sql(
        "SELECT id FROM clickman_projects WHERE id=$1 FOR UPDATE",
        vec![project.into()],
    ))
    .await?
    .ok_or_else(|| invalid("project not found"))?;
    let previous=tx.query_one_raw(sql("SELECT version,definition FROM clickman_message_templates WHERE project_id=$1 AND key=$2 ORDER BY version DESC LIMIT 1",vec![project.into(),key.into()])).await?;
    let definition = serde_json::to_value(template).map_err(invalid)?;
    let mut version = 1;
    if let Some(row) = previous {
        if sample.is_none() || row.try_get::<Value>("", "definition")? == definition {
            return Ok(());
        }
        if row.try_get::<Value>("", "definition")?["type"] != template.channel() {
            return Err(invalid("an existing template keeps its channel"));
        }
        version += row.try_get::<i32>("", "version")?;
    }
    if let Template::Email { stream, .. } = template {
        crate::mail::stream(&tx, project, stream).await?;
    }
    let default_sample;
    let sample = match sample {
        Some(vars) => vars,
        None => {
            default_sample = registry.template_sample();
            &default_sample
        }
    };
    let rendered = template.delivery(registry, project, sample, None)?;
    // Keep only reusable work. Other fields can depend on the recipient even
    // when the HTML is static. Never store the rendered sample as a whole.
    let compiled = rendered["html"]
        .as_str()
        .filter(|_| template.has_static_html())
        .map(|html| json!({"compiler_version": COMPILER_VERSION, "html": html}));
    crate::template_context::check_template_edit(&tx, project, registry, key, template).await?;
    tx.execute_raw(sql(
        "INSERT INTO clickman_message_templates(project_id,key,version,channel,definition,created_at,compiled)
         VALUES($1,$2,$3,$4,$5,$6,$7)",
        vec![
            project.into(),
            key.into(),
            version.into(),
            template.channel().into(),
            definition.into(),
            now.into(),
            compiled.into(),
        ],
    ))
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Exercise the current draft without enrolling anyone or executing campaign actions.
pub async fn send_test(
    storage: &Storage,
    registry: &Registry,
    project: Uuid,
    template: &Template,
    email: &str,
    variables: &Value,
) -> Result<()> {
    let email = crate::mail::mailbox(email)?;
    let data = template.delivery(registry, project, variables, None)?;
    let id = Uuid::new_v4();
    match template {
        Template::InApp { .. } => {
            let tx = storage.connection().begin().await?;
            // Erasure holds the exclusive project lock. Resolve the current identity
            // after acquiring its shared counterpart, before inserting the draft.
            tx.query_one_raw(sql(
                "SELECT id FROM clickman_projects WHERE id=$1 FOR KEY SHARE",
                vec![project.into()],
            ))
            .await?
            .ok_or_else(|| invalid("project not found"))?;
            let recipient = crate::mail::test_recipient(&tx, registry, project, &email)
                .await?
                .ok_or_else(|| invalid("no account with this email in this project"))?;
            tx.execute_raw(sql(
                "INSERT INTO clickman_message_deliveries(id,project_id,recipient,type,data,created_at)
                 VALUES($1,$2,$3,'in_app',$4,now())",
                vec![id.into(),project.into(),recipient.id.into(),data.into()],
            )).await?;
            tx.commit().await?;
        }
        Template::Email { stream, .. } => {
            let route = crate::mail::stream(storage.connection(), project, stream).await?;
            let authorize = async || {
                use crate::actions::Failure;
                if route.class == crate::mail::Class::Marketing {
                    let contact = crate::mail::test_recipient(
                        storage.connection(),
                        registry,
                        project,
                        &email,
                    )
                    .await
                    .map_err(|error| match error {
                        clickman_storage::Error::Invalid(message) => Failure::Permanent(message),
                        _ => Failure::Retry("test recipient lookup unavailable".into()),
                    })?;
                    if contact.is_some_and(|r| !r.marketing) {
                        return Err(Failure::Skipped(
                            "recipient has opted out of marketing email".into(),
                        ));
                    }
                }
                Ok(())
            };
            authorize().await.map_err(test_send_error)?;
            let message = crate::mail::Outgoing {
                id,
                stream: &route,
                address: &email,
                data: &data,
            };
            registry
                .adapters
                .deliver(storage, project, message, authorize())
                .await
                .map_err(test_send_error)?;
        }
    }
    Ok(())
}

fn test_send_error(failure: crate::actions::Failure) -> clickman_storage::Error {
    use crate::actions::Failure::*;
    match failure {
        Skipped(message) | Permanent(message) | Retry(message) => invalid(message),
        Uncertain(_) => {
            invalid("provider acceptance is unknown; check the provider before sending again")
        }
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;

    #[test]
    fn delivery_reuses_only_current_static_fields_and_keeps_personalization() {
        let registry = Registry::default();
        let variables = json!({"externalId":"Alice & Bob"});
        let prepare = |html: &str, compiled: Value| {
            let template: Template = serde_json::from_value(json!({
                "type":"in_app", "text":"Hello {{ externalId }}", "html":html,
            }))
            .unwrap();
            template
                .delivery(&registry, Uuid::nil(), &variables, Some(compiled))
                .unwrap()
        };
        let source = "<b onclick='discard()'>Original</b>";
        let current = json!({"compiler_version":COMPILER_VERSION, "html":"<b>Prepared</b>"});
        let message = prepare(source, current.clone());
        assert_eq!(message["text"], "Hello Alice & Bob");
        assert_eq!(message["html"], "<b>Prepared</b>");
        assert_eq!(
            prepare("<b>{{ externalId }}</b>", current)["html"],
            "<b>Alice &amp; Bob</b>"
        );
        for unusable in [
            json!({"compiler_version":0, "html":"stale"}),
            json!({"compiler_version":COMPILER_VERSION, "unknown":"other format"}),
        ] {
            assert_eq!(prepare(source, unusable)["html"], "<b>Original</b>");
        }
    }

    #[test]
    fn html_and_text_compare_the_same_liquid_values() {
        let registry = Registry::default();
        let sample = json!({"team": "R&D <Lab>", "suffix": "quoted\"word"});
        let source = r#"{% if team == 'R&D <Lab>' %}{% unless suffix == "n/a" %}{{- team -}}:{{ suffix }}{% endunless %}{% else %}wrong{% endif %}"#;
        for mut body in [
            json!({"type":"in_app"}),
            json!({"type":"email","stream":"test","from":"qa@example.test","reply_to":"qa@example.test","subject":"A message"}),
        ] {
            body["text"] = json!(source);
            body["html"] = json!(format!(
                "<b>{source}</b>{{{{ 'ok}}}}' }}}} | {{{{ team | escape }}}}"
            ));
            let message: Template = serde_json::from_value(body).unwrap();
            let rendered = message.render(&registry, Uuid::nil(), &sample).unwrap();
            assert_eq!(rendered["text"], r#"R&D <Lab>:quoted"word"#);
            assert_eq!(
                rendered["html"],
                "<b>R&amp;D &lt;Lab&gt;:quoted&quot;word</b>ok}} | R&amp;D &lt;Lab&gt;"
            );
        }
    }

    #[test]
    fn rendered_fields_have_an_output_limit() {
        let registry = Registry::default();
        let sample = json!({"line": "a".repeat(16384)});
        for field in ["text", "html"] {
            let mut body = json!({"type":"in_app","text":"fallback"});
            body[field] = json!("{{ line }}".repeat(8));
            let exact: Template = serde_json::from_value(body.clone()).unwrap();
            assert_eq!(
                exact.render(&registry, Uuid::nil(), &sample).unwrap()[field]
                    .as_str()
                    .unwrap()
                    .len(),
                128 * 1024
            );
            body[field] = json!("{{ line }}".repeat(9));
            let larger: Template = serde_json::from_value(body).unwrap();
            let Err(error) = larger.render(&registry, Uuid::nil(), &sample) else {
                panic!("the renderer accepted an oversized field");
            };
            assert!(error.to_string().contains("rendered field"));
        }
    }
}
