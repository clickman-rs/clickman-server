use async_graphql::{Request, Variables};
use chrono::{TimeDelta, Utc};
use clickman_engine::{
    Engine,
    campaigns::{
        actions::{Command, Failure, MailChannel, MailRecipient, Registry, TestRecipient},
        campaigns::{self, Campaign},
        mail::{self, Stream},
        reports, templates, worker,
    },
};
use clickman_storage::{Access, Result, Role, Storage, sql};
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::Notify;
use uuid::Uuid;

async fn owned() -> Storage {
    assert_eq!(std::env::var("CLICKMAN_TEST_OWNED").as_deref(), Ok("1"));
    let db = Storage::connect(&std::env::var("TEST_DATABASE_URL").unwrap(), 8)
        .await
        .unwrap();
    db.migrate().await.unwrap();
    db
}

async fn project(db: &Storage) -> Uuid {
    db.create_project(&format!("template-{}", Uuid::new_v4()), "Templates")
        .await
        .unwrap()
        .id
}

async fn counts(db: &Storage, project: Uuid) -> Value {
    db.connection().query_one_raw(sql(
        "SELECT jsonb_build_array((SELECT count(*) FROM clickman_mail_contacts WHERE project_id=$1),
         (SELECT count(*) FROM clickman_message_deliveries WHERE project_id=$1)) AS counts",
        vec![project.into()],
    )).await.unwrap().unwrap().try_get("", "counts").unwrap()
}

async fn erase(engine: &Engine, project: Uuid, account: &str) -> bool {
    let result = engine
        .schema()
        .execute(
            Request::new(
                "mutation($p:UUID!, $id:String!){eraseActor(projectId:$p,externalId:$id)}",
            )
            .data(Access::project(project, Role::Admin))
            .variables(Variables::from_json(json!({"p":project,"id":account}))),
        )
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    result.data.into_json().unwrap()["eraseActor"]
        .as_bool()
        .unwrap()
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn erasure_removes_contacts_and_test_messages_for_the_identity_family_in_its_project() {
    let db = owned().await;
    let one = project(&db).await;
    let two = project(&db).await;
    let engine = Engine::new(db.clone()).unwrap();
    let registry = Registry::default();
    let key = db.issue_write_key(one, "qa").await.unwrap();
    let source = db.write_identity(&key.token).await.unwrap().unwrap();
    let alias = format!("anon:{}", Uuid::new_v4());
    let literal = serde_json::from_value(json!({"type":"in_app","text":"From a draft"})).unwrap();
    db.link_identity(&source, &alias, "account", Utc::now())
        .await
        .unwrap();
    for (project, actor, email) in [
        (one, alias.as_str(), "alias@example.test"),
        (one, "account", "person@example.test"),
        (two, "account", "person@example.test"),
    ] {
        mail::save_contact(&db, project, actor, email, false)
            .await
            .unwrap();
        templates::send_test(
            &db,
            &registry,
            project,
            &literal,
            &format!("QA <{email}>"),
            &json!({}),
        )
        .await
        .unwrap();
    }
    assert_eq!(counts(&db, one).await, json!([2, 2]));
    assert!(erase(&engine, one, "account").await);
    assert!(!erase(&engine, one, "account").await);
    assert_eq!(counts(&db, one).await, json!([0, 0]));
    assert_eq!(counts(&db, two).await, json!([1, 1]));
    assert!(
        erase(&engine, two, "account").await,
        "an account with only a draft/contact still had data"
    );
    assert_eq!(counts(&db, two).await, json!([0, 0]));
}

#[derive(Default)]
struct GatedLookup {
    resolved: Notify,
    resume: Notify,
}
#[async_trait::async_trait]
impl MailChannel for GatedLookup {
    fn allows_sender(&self, _: Uuid, _: &str) -> bool {
        true
    }
    fn sample(&self) -> Value {
        json!({})
    }
    async fn test_recipient(&self, _: Uuid, _: &str) -> Result<Option<TestRecipient>> {
        self.resolved.notify_one();
        self.resume.notified().await;
        Ok(Some(TestRecipient {
            id: "account".into(),
            marketing: true,
        }))
    }
    async fn recipient(
        &self,
        _: &Command<'_>,
        _: &Stream,
    ) -> std::result::Result<MailRecipient, Failure> {
        unreachable!("the draft is in-app")
    }
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn account_erasure_waits_for_an_in_app_test_already_resolving_its_recipient() {
    let db = owned().await;
    let project = project(&db).await;
    let gate = Arc::new(GatedLookup::default());
    let mut registry = Registry::default();
    registry.mail = Some(gate.clone());
    let writer = db.clone();
    let delivery = tokio::spawn(async move {
        let template = serde_json::from_value(json!({"type":"in_app","text":"test"})).unwrap();
        templates::send_test(
            &writer,
            &registry,
            project,
            &template,
            "user@example.test",
            &json!({}),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), gate.resolved.notified())
        .await
        .unwrap();
    let cleaner = db.clone();
    let mut erasure =
        tokio::spawn(async move { reports::erase_recipient(&cleaner, project, "account").await });
    // The dedicated host lookup is paused after authorization, before INSERT.
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut erasure)
            .await
            .is_err()
    );
    gate.resume.notify_one();
    delivery.await.unwrap().unwrap();
    erasure.await.unwrap().unwrap();
    assert_eq!(counts(&db, project).await, json!([0, 0]));
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn binding_and_activation_check_every_template_branch_against_the_real_trigger() {
    let db = owned().await;
    let project = project(&db).await;
    let registry = Registry::default();
    let now = Utc::now();
    let campaign: Campaign = serde_json::from_value(json!({
        "key":"team","name":"Team","entry_trigger":"event:team_chosen",
        "steps":[{"key":"first","trigger":"entry","actions":[{"id":"message","template":"draft"}]}]
    }))
    .unwrap();
    let private = serde_json::from_value(json!({"type":"in_app","text":"{% if externalId == 'other' %}{{ team }}{% else %}Hello{% endif %}"})).unwrap();
    let sample = json!({"externalId":"tester","team":"QA"});
    templates::save_version(
        &db,
        &registry,
        project,
        "draft",
        &private,
        Some(&sample),
        now,
    )
    .await
    .unwrap();
    let err = campaigns::save(&db, &registry, project, &campaign, false, now)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("team"), "{err}");
    let unknown_condition = serde_json::from_value(
        json!({"type":"in_app","text":"{% if team == 'other' %}Joined{% else %}Hello{% endif %}"}),
    )
    .unwrap();
    templates::save_version(
        &db,
        &registry,
        project,
        "draft",
        &unknown_condition,
        Some(&sample),
        now,
    )
    .await
    .unwrap();
    let err = campaigns::save(&db, &registry, project, &campaign, false, now)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("team"), "{err}");
    let supported = serde_json::from_value(
        json!({"type":"in_app","text":"Participant {{ externalId }} in {{ campaign }}"}),
    )
    .unwrap();
    templates::save(&db, &registry, project, "draft", &supported, false, now)
        .await
        .unwrap();
    let id = campaigns::save(&db, &registry, project, &campaign, false, now)
        .await
        .unwrap();
    campaigns::set_state(&db, &registry, project, id, "active", now)
        .await
        .unwrap();
    let err = templates::save_version(
        &db,
        &registry,
        project,
        "draft",
        &private,
        Some(&sample),
        now,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("team"), "{err}");
    // A definition saved under an older registry is checked on activation.
    campaigns::set_state(&db, &registry, project, id, "paused", now)
        .await
        .unwrap();
    db.connection().execute_raw(sql("UPDATE clickman_message_templates SET definition=$2 WHERE project_id=$1 AND key='draft' AND version=(SELECT max(version) FROM clickman_message_templates WHERE project_id=$1 AND key='draft')",vec![project.into(),serde_json::to_value(&private).unwrap().into()])).await.unwrap();
    let err = campaigns::set_state(&db, &registry, project, id, "active", now)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("team"), "{err}");
    assert_eq!(
        reports::definitions(&db, project).await.unwrap()[0]["state"],
        "paused"
    );
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn delayed_actions_keep_their_template_context_and_erasure_keeps_the_lifetime_limit() {
    let db = owned().await;
    let project = project(&db).await;
    let mut registry = Registry::default();
    registry
        .host_events
        .insert("joined".into(), "Joined".into());
    let now = Utc::now();
    for (key, body) in [
        ("original", "Queued {{ externalId }}"),
        ("replacement", "New step"),
    ] {
        let template = serde_json::from_value(json!({"type":"in_app","text":body})).unwrap();
        templates::save(&db, &registry, project, key, &template, false, now)
            .await
            .unwrap();
    }
    let mut config: Campaign = serde_json::from_value(json!({
        "key":"one","name":"One place","maximum":1,"entry_trigger":"host:joined",
        "steps":[{"key":"later","trigger":"entry","template":"original","delay_seconds":60}]
    }))
    .unwrap();
    let id = campaigns::save(&db, &registry, project, &config, false, now)
        .await
        .unwrap();
    campaigns::set_state(&db, &registry, project, id, "active", now)
        .await
        .unwrap();
    campaigns::host_event(&db, project, Uuid::new_v4(), "first", "joined", now)
        .await
        .unwrap();
    assert!(campaigns::advance(&db, project).await.unwrap());
    config.steps[0].template = Some("replacement".into());
    campaigns::save(&db, &registry, project, &config, false, now)
        .await
        .unwrap();
    let unsupported = serde_json::from_value(json!({"type":"in_app","text":"{{ team }}"})).unwrap();
    let sample = json!({"team":"QA"});
    let error = templates::save_version(
        &db,
        &registry,
        project,
        "original",
        &unsupported,
        Some(&sample),
        now,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("team"), "{error}");
    let due = now + TimeDelta::minutes(1);
    worker::tick(&db, &registry, project, due).await.unwrap();
    let history = reports::history(&db, project, id, "releases", 0)
        .await
        .unwrap();
    assert_eq!(history[0]["data"]["text"], "Queued first");
    // The delivered snapshot is immutable and no remaining job uses this version.
    templates::save_version(
        &db,
        &registry,
        project,
        "original",
        &unsupported,
        Some(&sample),
        due,
    )
    .await
    .unwrap();
    let engine = Engine::new(db.clone()).unwrap();
    assert!(erase(&engine, project, "first").await);
    campaigns::host_event(&db, project, Uuid::new_v4(), "next", "joined", due)
        .await
        .unwrap();
    assert!(campaigns::advance(&db, project).await.unwrap());
    assert_eq!(
        reports::definitions(&db, project).await.unwrap()[0]["occupied"],
        1
    );
    for kind in ["participants", "jobs", "releases"] {
        assert!(
            reports::history(&db, project, id, kind, 0)
                .await
                .unwrap()
                .is_empty(),
            "{kind}"
        );
    }
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn text_only_templates_keep_one_source_and_no_compiled_copy() {
    let db = owned().await;
    let id = project(&db).await;
    let registry = Registry::default();
    let template = serde_json::from_value(json!({"type":"in_app","text":"Hello"})).unwrap();
    for _ in 0..2 {
        templates::save(&db, &registry, id, "plain", &template, false, Utc::now())
            .await
            .unwrap();
    }
    let rows = db
        .connection()
        .query_all_raw(sql(
            "SELECT definition->>'text' AS body, compiled IS NULL AS uncached
             FROM clickman_message_templates WHERE project_id=$1 AND key='plain'",
            vec![id.into()],
        ))
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].try_get::<String>("", "body").unwrap(), "Hello");
    assert!(rows[0].try_get::<bool>("", "uncached").unwrap());
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn template_source_is_editable_and_delivery_compiles_the_correct_version() {
    let db = owned().await;
    let id = project(&db).await;
    let registry = Registry::default();
    let email = "test@example.test";
    mail::save_contact(&db, id, "sample", email, false)
        .await
        .unwrap();
    for (version, source) in [
        (
            1,
            "<style>b { color: red }</style><b onclick='x()'>Hello</b>",
        ),
        (
            2,
            "<style>b { color: blue }</style><b onclick='x()'>{{ externalId }}</b>",
        ),
    ] {
        let template = serde_json::from_value(
            json!({"type":"in_app","text":"Hello {{ externalId }}","html":source}),
        )
        .unwrap();
        templates::save(&db, &registry, id, "example", &template, false, Utc::now())
            .await
            .unwrap();
        let row = db.connection().query_one_raw(sql(
            "SELECT definition, compiled FROM clickman_message_templates WHERE project_id=$1 AND key='example' AND version=$2",
            vec![id.into(),version.into()]
        )).await.unwrap().unwrap();
        assert_eq!(
            row.try_get::<Value>("", "definition").unwrap()["html"],
            source
        );
        let listed = reports::templates(&db, id).await.unwrap();
        assert!(listed[0].get("compiled").is_none());
        assert_eq!(listed[0]["definition"]["html"], source);
        assert_eq!(listed[0]["version"], version);
        let compiled = row.try_get::<Option<Value>>("", "compiled").unwrap();
        if version == 1 {
            let fields = compiled.unwrap();
            assert_eq!(fields["compiler_version"], 1);
            assert!(fields.get("text").is_none());
            let html = fields["html"].as_str().unwrap();
            assert!(html.contains("red") && !html.contains("onclick"));
        } else {
            assert!(compiled.is_none());
            templates::send_test(
                &db,
                &registry,
                id,
                &template,
                email,
                &json!({"externalId":"Me & You"}),
            )
            .await
            .unwrap();
            let message = db.connection().query_one_raw(sql(
                "SELECT data->>'html' AS html FROM clickman_message_deliveries WHERE project_id=$1",
                vec![id.into()]
            )).await.unwrap().unwrap().try_get::<String>("", "html").unwrap();
            assert!(
                message.contains("blue")
                    && message.contains("Me &amp; You")
                    && !message.contains("onclick"),
                "{message}"
            );
        }
    }
}
