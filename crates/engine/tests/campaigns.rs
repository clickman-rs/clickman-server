use chrono::{TimeDelta, Utc};
use clickman_engine::campaigns::{
    actions::Registry,
    campaigns::{self, Campaign},
    reports, templates, worker,
};
use clickman_storage::{Storage, sql};
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires owned PostgreSQL"]
async fn concurrent_final_seat_and_reordered_turns_keep_all_five_hundred_second_steps() {
    assert_eq!(std::env::var("CLICKMAN_TEST_OWNED").as_deref(), Ok("1"));
    let storage = Storage::connect(&std::env::var("TEST_DATABASE_URL").unwrap(), 12)
        .await
        .unwrap();
    storage.migrate().await.unwrap();
    let project = storage
        .create_project(&format!("race-{}", Uuid::new_v4()), "Race")
        .await
        .unwrap()
        .id;
    use clickman_destinations::{SecretResolver, WebhookSender, credential_prefix};
    use std::sync::{Arc, Mutex};
    struct QaSecrets;
    #[async_trait::async_trait]
    impl SecretResolver for QaSecrets {
        async fn resolve(&self, p: Uuid, r: &str) -> clickman_destinations::Result<String> {
            clickman_destinations::validate_reference(p, r)?;
            Ok("local-race-fixture-secret".into())
        }
    }
    let deliveries = Arc::new(Mutex::new(std::collections::BTreeSet::<String>::new()));
    let captured = deliveries.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/hook", listener.local_addr().unwrap());
    let receiver = axum::Router::new().route(
        "/hook",
        axum::routing::post(move |axum::Json(payload): axum::Json<Value>| {
            let captured = captured.clone();
            async move {
                captured
                    .lock()
                    .unwrap()
                    .insert(payload["externalId"].as_str().unwrap().to_owned());
                axum::http::StatusCode::NO_CONTENT
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, receiver).await.unwrap() });
    let mut registry = Registry::new(
        WebhookSender::default()
            .allow_private_networks(true)
            .with_secrets(Arc::new(QaSecrets)),
    );
    registry
        .host_events
        .insert("login".into(), "App sign-in".into());
    registry
        .host_events
        .insert("turn".into(), "User turn".into());
    let start = Utc::now();
    let template = serde_json::from_value(json!({"type":"in_app","text":"one"})).unwrap();
    templates::save(
        &storage, &registry, project, "receipt", &template, false, start,
    )
    .await
    .unwrap();
    let definition:Campaign=serde_json::from_value(json!({"key":"race","name":"500 seats","entry_trigger":"host:login","maximum":500,
        "steps":[{"key":"first","trigger":"entry","actions":[{"id":"webhook","action":"webhook","settings":{"url":endpoint,"signing_ref":format!("{}SIGNING",credential_prefix(project))}},{"id":"notice","template":"receipt","after":"webhook"}]},{"key":"second","trigger":"host:turn","requires":"first","template":"receipt"}]})).unwrap();
    let id = campaigns::save(&storage, &registry, project, &definition, false, start)
        .await
        .unwrap();
    campaigns::set_state(&storage, &registry, project, id, "active", start)
        .await
        .unwrap();
    let admission = start + TimeDelta::seconds(1);
    for i in 0..499 {
        campaigns::host_event(
            &storage,
            project,
            Uuid::new_v4(),
            &i.to_string(),
            "login",
            admission,
        )
        .await
        .unwrap();
        assert!(campaigns::advance(&storage, project).await.unwrap());
    }
    for i in 499..501 {
        campaigns::host_event(
            &storage,
            project,
            Uuid::new_v4(),
            &i.to_string(),
            "turn",
            admission + TimeDelta::seconds(1),
        )
        .await
        .unwrap();
        campaigns::advance(&storage, project).await.unwrap();
    }
    let compete = async |account: &str| {
        let event = Uuid::new_v4();
        for _ in 0..2 {
            campaigns::host_event(&storage, project, event, account, "login", admission)
                .await
                .unwrap();
        }
        campaigns::advance(&storage, project).await.unwrap();
    };
    tokio::join!(compete("499"), compete("500"));
    while campaigns::advance(&storage, project).await.unwrap() {}
    campaigns::set_state(
        &storage,
        &registry,
        project,
        id,
        "closed",
        admission + TimeDelta::seconds(2),
    )
    .await
    .unwrap();
    for i in 0..499 {
        campaigns::host_event(
            &storage,
            project,
            Uuid::new_v4(),
            &i.to_string(),
            "turn",
            admission + TimeDelta::seconds(3),
        )
        .await
        .unwrap();
    }
    for _ in 0..20 {
        let now = admission + TimeDelta::seconds(4);
        let (a, b) = tokio::join!(
            worker::tick(&storage, &registry, project, now),
            worker::tick(&storage, &registry, project, now)
        );
        a.unwrap();
        b.unwrap();
    }
    let rows = reports::definitions(&storage, project).await.unwrap();
    assert_eq!(rows[0]["occupied"], 500);
    let row=storage.connection().query_one_raw(sql("SELECT count(*) AS members,
        (SELECT count(*) FROM clickman_campaign_action_runs WHERE campaign_id=$1 AND status='succeeded') AS jobs,
        (SELECT count(*) FROM clickman_message_deliveries WHERE project_id=$2) AS releases
        FROM clickman_campaign_members WHERE campaign_id=$1",vec![id.into(),project.into()])).await.unwrap().unwrap();
    assert_eq!(
        (
            row.try_get::<i64>("", "members").unwrap(),
            row.try_get::<i64>("", "jobs").unwrap(),
            row.try_get::<i64>("", "releases").unwrap()
        ),
        (500, 1500, 1000)
    );
    assert_eq!(deliveries.lock().unwrap().len(), 500);
    server.abort();
    check_inbox_audiences(&storage, project).await;
}

async fn check_inbox_audiences(storage: &Storage, project: Uuid) {
    use axum::{
        body::Body,
        http::{HeaderMap, Request, StatusCode},
    };
    use clickman_engine::in_app::{AppSessions, Audience, Inbox};
    use http_body_util::BodyExt;
    use std::{sync::Arc, time::Duration};
    use tower::ServiceExt;

    struct Sessions {
        project: Uuid,
        other: Uuid,
    }
    #[async_trait::async_trait]
    impl AppSessions for Sessions {
        async fn audience(&self, headers: &HeaderMap) -> Result<Audience, StatusCode> {
            match headers.get("authorization").and_then(|h| h.to_str().ok()) {
                Some("Bearer proper-session") => Ok((self.project, "0".into())),
                Some("Bearer second-project-session") => Ok((self.other, "0".into())),
                Some("Bearer another-account-session") => {
                    Ok((self.project, "never-enrolled".into()))
                }
                _ => Err(StatusCode::UNAUTHORIZED),
            }
        }
    }
    let other = storage
        .create_project(&format!("other-{}", Uuid::new_v4()), "Second project")
        .await
        .unwrap()
        .id;
    let connection = sea_orm::Database::connect(std::env::var("TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let router = Inbox::new(connection).router(Arc::new(Sessions { project, other }));
    let request = |method: &'static str, path: &str, credential: &'static str| {
        router.clone().oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", credential)
                .body(Body::empty())
                .unwrap(),
        )
    };
    let id = storage.connection().query_one_raw(sql("SELECT id FROM clickman_message_deliveries WHERE project_id=$1 AND recipient='0' ORDER BY created_at,sequence LIMIT 1", vec![project.into()])).await.unwrap().unwrap().try_get::<Uuid>("","id").unwrap();
    let ack = format!("/releases/{id}/shown");
    // Two devices are allowed to see the same unacknowledged release.
    for _ in 0..2 {
        let mut body = request("GET", "/releases", "Bearer proper-session")
            .await
            .unwrap()
            .into_body();
        let first = tokio::time::timeout(Duration::from_secs(3), body.frame())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_data()
            .unwrap();
        assert!(
            std::str::from_utf8(&first)
                .unwrap()
                .contains(&id.to_string())
        );
    }
    for credential in [
        "Bearer second-project-session",
        "Bearer another-account-session",
    ] {
        let mut response = request("GET", "/releases?recipient=0", credential)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), response.body_mut().frame())
                .await
                .is_err()
        );
        assert_eq!(
            request("POST", &ack, credential).await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        request("GET", "/releases", "Bearer source-write-key")
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        request("POST", &ack, "Bearer source-write-key")
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    for _ in 0..2 {
        assert_eq!(
            request("POST", &ack, "Bearer proper-session")
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT
        );
    }
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL"]
async fn segment_reentry_respects_each_step_frequency_and_template_versions() {
    use clickman_protocol::Event;
    assert_eq!(std::env::var("CLICKMAN_TEST_OWNED").as_deref(), Ok("1"));
    let storage = Storage::connect(&std::env::var("TEST_DATABASE_URL").unwrap(), 8)
        .await
        .unwrap();
    storage.migrate().await.unwrap();
    let project = storage
        .create_project(&format!("segment-{}", Uuid::new_v4()), "Frequency")
        .await
        .unwrap()
        .id;
    storage
        .update_settings(
            project,
            clickman_storage::ProjectSettings {
                rotation_lag_seconds: 0,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let segment=storage.save_segment(project,json!({"key":"open","name":"Opened in last day","rule":{"kind":"event","filter":{"event":"open"},"range":"1d"}}),true,false).await.unwrap();
    let registry = Registry::default();
    let first = Utc::now() + TimeDelta::seconds(2);
    let before = serde_json::from_value(json!({
        "type": "in_app", "text": "before {{ externalId }}"
    }))
    .unwrap();
    let after = serde_json::from_value(json!({
        "type": "in_app", "text": "after {{ externalId }} in {{ segment.key }}",
        "html": "<strong>{{ externalId }}</strong>", "presentation": "modal"
    }))
    .unwrap();
    templates::save(&storage, &registry, project, "msg", &before, false, first)
        .await
        .unwrap();
    let campaign:Campaign=serde_json::from_value(json!({"key":"limits","name":"Frequency","entry_trigger":format!("segment:{}",segment.id),
        "steps":[{"key":"one","trigger":"entry","template":"msg"},{"key":"all","trigger":"entry","template":"msg","frequency":"each_entry"},
        {"key":"two","trigger":"entry","template":"msg","frequency":{"up_to":2}}]})).unwrap();
    let id = campaigns::save(&storage, &registry, project, &campaign, false, first)
        .await
        .unwrap();
    campaigns::set_state(&storage, &registry, project, id, "active", first)
        .await
        .unwrap();
    for pass in 0..3 {
        let now = first + TimeDelta::days(pass * 3);
        if pass > 0 {
            storage
                .evaluate_segments(project, now - TimeDelta::hours(1))
                .await
                .unwrap();
            let sample = json!({"externalId":"tester","segment":{"key":"sample"}});
            templates::save_version(
                &storage,
                &registry,
                project,
                "msg",
                &after,
                Some(&sample),
                now,
            )
            .await
            .unwrap();
        }
        storage
            .insert_server(
                project,
                "qa",
                &[Event {
                    message_id: Uuid::new_v4(),
                    event: "open".into(),
                    external_id: "actor".into(),
                    occurred_at: time::OffsetDateTime::from_unix_timestamp_nanos(
                        now.timestamp_nanos_opt().unwrap().into(),
                    )
                    .unwrap(),
                    properties: Default::default(),
                    context: Default::default(),
                }],
                now,
            )
            .await
            .unwrap();
        storage.rotate(project, now).await.unwrap();
        assert_eq!(storage.evaluate_segments(project, now).await.unwrap(), 1);
        worker::tick(&storage, &registry, project, now + TimeDelta::seconds(1))
            .await
            .unwrap();
    }
    let jobs = reports::history(&storage, project, id, "jobs", 0)
        .await
        .unwrap();
    for (key, count) in [("one", 1), ("all", 3), ("two", 2)] {
        assert_eq!(
            jobs.iter()
                .filter(|j| j["step"] == key && j["status"] == "succeeded")
                .count(),
            count
        );
    }
    let releases = reports::history(&storage, project, id, "releases", 0)
        .await
        .unwrap();
    assert_eq!(
        releases
            .iter()
            .filter(|r| r["data"]["text"] == "before actor"
                && r["data"]["presentation"] == "notification"
                && r["data"]["html"].is_null())
            .count(),
        3
    );
    assert_eq!(
        releases
            .iter()
            .filter(|r| r["data"]["text"] == "after actor in open"
                && r["data"]["presentation"] == "modal"
                && r["data"]["html"] == "<strong>actor</strong>")
            .count(),
        3
    );
    assert_eq!(
        reports::definitions(&storage, project).await.unwrap()[0]["occupied"],
        1
    );
}

#[test]
fn liquid_preview_interpolates_text_and_rejects_unknown_variables() {
    let t: templates::Template =
        serde_json::from_value(json!({"type":"in_app","text":"Welcome {{ name }}"})).unwrap();
    let registry = Registry::default();
    assert_eq!(
        t.render(&registry, Uuid::nil(), &json!({"name":"Ada"}))
            .unwrap()["text"],
        "Welcome Ada"
    );
    assert!(t.render(&registry, Uuid::nil(), &Value::Null).is_err());
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL"]
async fn confirmed_audiences_and_historical_track_triggers_keep_separate_sources() {
    use clickman_protocol::Event;
    assert_eq!(std::env::var("CLICKMAN_TEST_OWNED").as_deref(), Ok("1"));
    let storage = Storage::connect(&std::env::var("TEST_DATABASE_URL").unwrap(), 4)
        .await
        .unwrap();
    storage.migrate().await.unwrap();
    let project = storage
        .create_project(&format!("events-{}", Uuid::new_v4()), "Sources")
        .await
        .unwrap()
        .id;
    let now = Utc::now();
    let mut registry = Registry::default();
    registry.set_project_events(
        project,
        std::collections::BTreeMap::from([("sent".into(), "Message sent".into())]),
    );
    assert!(registry.events(project).contains_key("sent"));
    assert!(registry.events(Uuid::new_v4()).is_empty());
    let shared_id = Uuid::new_v4();
    campaigns::host_event(
        &storage,
        project,
        shared_id,
        "confirmed-account",
        "sent",
        now,
    )
    .await
    .unwrap();
    let event = Event {
        message_id: shared_id,
        event: "sent".into(),
        external_id: "tracked-account".into(),
        occurred_at: time::OffsetDateTime::from_unix_timestamp_nanos(
            now.timestamp_nanos_opt().unwrap().into(),
        )
        .unwrap(),
        properties: serde_json::from_value(json!({"item":"fixture"})).unwrap(),
        context: Default::default(),
    };
    let anonymous = Event {
        external_id: "*".into(),
        message_id: Uuid::new_v4(),
        ..event.clone()
    };
    storage
        .insert_server(project, "fixture", &[event.clone(), anonymous], now)
        .await
        .unwrap();
    let segment=storage.save_segment(project,json!({"key":"senders","name":"Confirmed senders","rule":{"kind":"event","confirmed":true,"filter":{"event":"sent"},"range":"1d"}}),true,true).await.unwrap();
    assert_eq!(storage.evaluate_segments(project, now).await.unwrap(), 1);
    let recipients=storage.connection().query_all_raw(sql("SELECT payload->>'externalId' AS recipient FROM clickman_segment_entries WHERE segment_id=$1",vec![segment.id.into()])).await.unwrap();
    assert_eq!(
        recipients[0].try_get::<String>("", "recipient").unwrap(),
        "confirmed-account"
    );
    templates::save(
        &storage,
        &registry,
        project,
        "note",
        &serde_json::from_value(json!({"type":"in_app","text":"Hello"})).unwrap(),
        false,
        now,
    )
    .await
    .unwrap();
    let c=serde_json::from_value(json!({"key":"historical","name":"Historical event","entry_trigger":"event:sent","include_history":true,
        "steps":[{"key":"one","trigger":"entry","template":"note"}]})).unwrap();
    let id = campaigns::save(&storage, &registry, project, &c, false, now)
        .await
        .unwrap();
    for _ in 0..2 {
        campaigns::set_state(
            &storage,
            &registry,
            project,
            id,
            "active",
            now + TimeDelta::seconds(1),
        )
        .await
        .unwrap();
        while campaigns::advance(&storage, project).await.unwrap() {}
    }
    let members = reports::history(&storage, project, id, "participants", 0)
        .await
        .unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0]["recipient"], "tracked-account");
    assert_eq!(
        reports::history(&storage, project, id, "jobs", 0)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        storage
            .evaluate_segments(project, now + TimeDelta::days(2))
            .await
            .unwrap(),
        0
    );
    assert_eq!(storage.segments(project).await.unwrap()[0].members, 0);

    let later = now + TimeDelta::days(9);
    storage.rotate(project, later).await.unwrap();
    let existing = storage
        .save_destination(project, "existing", "webhook", json!({}))
        .await
        .unwrap();
    storage.prune(project, later).await.unwrap();
    let has_payload = || async {
        storage.connection().query_one_raw(sql(
            "SELECT properties IS NOT NULL AS raw FROM clickman_events WHERE project_id=$1 AND origin='event' AND message_id=$2",
            vec![project.into(), shared_id.into()]
        )).await.unwrap().unwrap().try_get::<bool>("","raw").unwrap()
    };
    assert!(
        has_payload().await,
        "pending destinations still need the full payload"
    );
    storage
        .delete_destination(project, existing.id)
        .await
        .unwrap();
    storage.prune(project, later).await.unwrap();
    assert!(
        !has_payload().await,
        "only the campaign receipt survives expiry"
    );
    assert_eq!(
        storage
            .insert_server(project, "fixture", &[event], later)
            .await
            .unwrap(),
        0
    );
    let new = storage
        .save_destination(project, "new", "webhook", json!({}))
        .await
        .unwrap();
    assert!(
        storage
            .connection()
            .query_one_raw(sql(
                "SELECT 1 FROM clickman_deliveries WHERE project_id=$1 AND destination_id=$2",
                vec![project.into(), new.id.into()]
            ))
            .await
            .unwrap()
            .is_none()
    );
}
