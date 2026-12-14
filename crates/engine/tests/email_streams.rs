use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use chrono::{TimeDelta, Utc};
use clickman_engine::campaigns::{
    actions::Registry,
    campaigns::{self, Campaign},
    mail::{self, Class, ProjectSecrets, Stream},
    templates, worker,
};
use clickman_storage::{Storage, sql};
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use uuid::Uuid;

fn stream(id: &str) -> Value {
    json!({"ID":id,"Name":id,"MessageStreamType":if id=="outbound"{"Transactional"}else{"Broadcasts"},
        "SubscriptionManagementConfiguration":{"UnsubscribeHandlingType":"Postmark"}})
}
#[derive(Default)]
struct Sink {
    messages: Mutex<Vec<Value>>,
    requests: AtomicUsize,
    pause_next_lookup: AtomicBool,
    lookup_started: tokio::sync::Notify,
    resume_lookup: tokio::sync::Notify,
    retry: Mutex<bool>,
}
async fn send(
    State(s): State<Arc<Sink>>,
    headers: HeaderMap,
    Json(data): Json<Value>,
) -> (StatusCode, Json<Value>) {
    assert_eq!(headers["X-Postmark-Server-Token"], "fixture-email-server");
    if data["MessageStream"] == "promo" && std::mem::take(&mut *s.retry.lock().unwrap()) {
        return (StatusCode::TOO_MANY_REQUESTS, Json(Value::Null));
    }
    s.messages.lock().unwrap().push(data);
    (
        StatusCode::OK,
        Json(json!({"ErrorCode":0,"MessageID":Uuid::new_v4()})),
    )
}
#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn project_streams_route_independent_releases_and_preserve_unsubscribes_after_rebinding() {
    assert_eq!(std::env::var("CLICKMAN_TEST_OWNED").as_deref(), Ok("1"));
    let db = Storage::connect(&std::env::var("TEST_DATABASE_URL").unwrap(), 6)
        .await
        .unwrap()
        .with_write_key_secret(b"owned-test-encryption-secret-for-email")
        .unwrap();
    db.migrate().await.unwrap();
    let project = db
        .create_project(&format!("mail-{}", Uuid::new_v4()), "Mail")
        .await
        .unwrap()
        .id;
    let other = db
        .create_project(&format!("mail-{}", Uuid::new_v4()), "Other")
        .await
        .unwrap()
        .id;
    let mut registry = Registry::default();
    let sink = Arc::new(Sink::default());
    *sink.retry.lock().unwrap() = true;
    let mock = Router::new()
        .route(
            "/message-streams",
            get(|| async {
                Json(json!({"MessageStreams":[stream("promo"),stream("news"),stream("outbound")]}))
            }),
        )
        .route(
            "/message-streams/{id}",
            get(|Path(id): Path<String>| async move { Json(stream(&id)) }),
        )
        .route(
            "/message-streams/{id}/suppressions/dump",
            get(|State(s): State<Arc<Sink>>| async move {
                if s.pause_next_lookup.swap(false, Ordering::AcqRel) {
                    s.lookup_started.notify_one();
                    s.resume_lookup.notified().await;
                }
                Json(json!({"Suppressions":[]}))
            }),
        )
        .route("/email", post(send))
        .layer(axum::middleware::from_fn({
            let sink = sink.clone();
            move |request, next: axum::middleware::Next| {
                sink.requests.fetch_add(1, Ordering::Relaxed);
                next.run(request)
            }
        }))
        .with_state(sink.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    registry.adapters.register(Arc::new(
        mail::Postmark::new(
            format!("http://{}", listener.local_addr().unwrap())
                .parse()
                .unwrap(),
        )
        .unwrap(),
    ));
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let adapters = &mut registry.adapters;
    adapters.configure(
        other,
        "postmark",
        ProjectSecrets {
            token: Some("env-only".into()),
            webhook_secret: Some("private-test-secret".into()),
        },
    );
    assert!(
        adapters
            .save_token(&db, other, "postmark", "cannot override")
            .await
            .is_err()
    );
    assert!(!adapters.verify_hook(project, "postmark", b"private-test-secret"));
    assert!(adapters.verify_hook(other, "postmark", b"private-test-secret"));
    assert_eq!(
        adapters.settings(&db, project).await.unwrap()["providers"][0]["source"],
        "missing"
    );
    adapters
        .save_token(&db, project, "postmark", "fixture-email-server")
        .await
        .unwrap();
    let visible = adapters.settings(&db, project).await.unwrap();
    assert_eq!(visible["providers"][0]["source"], "stored");
    assert!(!visible.to_string().contains("fixture-email-server"));
    let credential = db
        .connection()
        .query_one_raw(sql(
            "SELECT credential FROM clickman_mail_connections WHERE project_id=$1",
            vec![project.into()],
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<Vec<u8>>("", "credential")
        .unwrap();
    assert!(!credential.windows(20).any(|s| s == b"fixture-email-server"));
    let mut marketing = Stream {
        key: "onboarding".into(),
        name: "Onboarding".into(),
        class: Class::Marketing,
        adapter: "postmark".into(),
        external_id: "promo".into(),
    };
    let operational = Stream {
        key: "service".into(),
        name: "Service".into(),
        class: Class::Transactional,
        adapter: "postmark".into(),
        external_id: "outbound".into(),
    };
    assert!(
        adapters
            .bind(
                &db,
                project,
                &Stream {
                    external_id: "outbound".into(),
                    ..marketing.clone()
                },
                false
            )
            .await
            .is_err()
    );
    for item in [&marketing, &operational] {
        adapters.bind(&db, project, item, false).await.unwrap();
    }
    let start = Utc::now();
    for (key, stream) in [("offer", "onboarding"), ("service-note", "service")] {
        let t = serde_json::from_value(json!({
            "type":"email","stream":stream,"from":"qa@example.test","reply_to":"reply@example.test",
            "subject":"Test","text":"Original {{ externalId }}",
            "html":"<style>b { color: red }</style><b onclick='discard()'>Original</b>"
        }))
        .unwrap();
        templates::save(&db, &registry, project, key, &t, false, start)
            .await
            .unwrap();
    }
    let toast = serde_json::from_value(json!({"type":"in_app","text":"Ready"})).unwrap();
    templates::save(&db, &registry, project, "toast", &toast, false, start)
        .await
        .unwrap();
    registry
        .host_events
        .insert("confirmed".into(), "Confirmed".into());
    let c:Campaign=serde_json::from_value(json!({"key":"multi","name":"Multi","entry_trigger":"host:confirmed","steps":[{"key":"one","trigger":"entry","actions":[{"id":"toast","template":"toast"},{"id":"promo","template":"offer","after":"toast"},{"id":"news","template":"service-note","after":"toast"}]}]})).unwrap();
    let id = campaigns::save(&db, &registry, project, &c, false, start)
        .await
        .unwrap();
    campaigns::set_state(&db, &registry, project, id, "active", start)
        .await
        .unwrap();
    let first = start + TimeDelta::seconds(1);
    mail::save_contact(&db, project, "one", "person@example.test", true)
        .await
        .unwrap();
    campaigns::host_event(&db, project, Uuid::new_v4(), "one", "confirmed", first)
        .await
        .unwrap();
    worker::tick(&db, &registry, project, first).await.unwrap();
    assert_eq!(sink.messages.lock().unwrap().len(), 1);
    let changed=serde_json::from_value(json!({"type":"email","stream":"service","from":"qa@example.test","reply_to":"qa@example.test","subject":"Edited","text":"New"})).unwrap();
    templates::save(&db, &registry, project, "offer", &changed, false, first)
        .await
        .unwrap();
    worker::tick(&db, &registry, project, first + TimeDelta::minutes(1))
        .await
        .unwrap();
    {
        let sent = sink.messages.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["MessageStream"], "outbound");
        assert_eq!(sent[0]["TextBody"], "Original one");
        for message in sent.iter() {
            let html = message["HtmlBody"].as_str().unwrap();
            assert!(html.contains("Original") && html.contains("red") && !html.contains("onclick"));
        }
        assert_eq!(sent[1]["MessageStream"], "promo");
        assert!(
            sent[1]["TextBody"]
                .as_str()
                .unwrap()
                .contains("Original one\n\nUnsubscribe")
        );
        assert_eq!(sent[1]["ReplyTo"], "reply@example.test");
    }
    let change = json!({"MessageStream":"promo","RecordType":"SubscriptionChange","Recipient":"person@example.test","SuppressSending":true,"ChangedAt":first});
    registry
        .adapters
        .receive(&db, project, "postmark", &change)
        .await
        .unwrap();
    registry
        .adapters
        .receive(&db, project, "postmark", &change)
        .await
        .unwrap();
    let mut older = change.clone();
    older["ChangedAt"] = json!(start);
    older["SuppressSending"] = json!(false);
    registry
        .adapters
        .receive(&db, project, "postmark", &older)
        .await
        .unwrap();
    marketing.external_id = "news".into();
    registry
        .adapters
        .bind(&db, project, &marketing, false)
        .await
        .unwrap();
    assert!(
        registry
            .adapters
            .receive(&db, other, "postmark", &change)
            .await
            .is_err()
    );
    let fresh=serde_json::from_value(json!({"type":"email","stream":"onboarding","from":"qa@example.test","reply_to":"qa@example.test","subject":"Offer","text":"New"})).unwrap();
    templates::save(&db, &registry, project, "offer", &fresh, false, first)
        .await
        .unwrap();
    mail::save_contact(&db, project, "two", "person@example.test", true)
        .await
        .unwrap();
    campaigns::host_event(&db, project, Uuid::new_v4(), "two", "confirmed", first)
        .await
        .unwrap();
    worker::tick(&db, &registry, project, first + TimeDelta::minutes(2))
        .await
        .unwrap();
    {
        let sent = sink.messages.lock().unwrap();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[2]["MessageStream"], "outbound");
    }

    let draft = |stream: &str| {
        serde_json::from_value(json!({
            "type":"email","stream":stream,"from":"qa@example.test","reply_to":"reply@example.test",
            "subject":"QA","text":"Body",
        }))
        .unwrap()
    };
    let address = "Ada <qa@example.test>";
    mail::save_contact(&db, project, "qa", address, false)
        .await
        .unwrap();
    let before = sink.requests.load(Ordering::Relaxed);
    let declined = templates::send_test(
        &db,
        &registry,
        project,
        &draft("onboarding"),
        address,
        &json!({}),
    )
    .await
    .unwrap_err();
    assert!(declined.to_string().contains("opted out"));
    assert_eq!(sink.requests.load(Ordering::Relaxed), before);
    mail::set_suppression(
        &db,
        project,
        "onboarding",
        "Provider display <qa@example.test>",
        start,
        true,
    )
    .await
    .unwrap();
    mail::save_contact(&db, project, "qa", address, true)
        .await
        .unwrap();
    let suppressed = templates::send_test(
        &db,
        &registry,
        project,
        &draft("onboarding"),
        address,
        &json!({}),
    )
    .await
    .unwrap_err();
    assert!(suppressed.to_string().contains("suppressed"));
    assert_eq!(sink.requests.load(Ordering::Relaxed), before);
    templates::send_test(
        &db,
        &registry,
        project,
        &draft("service"),
        address,
        &json!({}),
    )
    .await
    .unwrap();
    assert_eq!(sink.requests.load(Ordering::Relaxed), before + 3);
    assert_eq!(
        sink.messages.lock().unwrap().last().unwrap()["To"],
        "qa@example.test"
    );
    let changing = "revoked@example.test";
    mail::save_contact(&db, project, "revoked", changing, true)
        .await
        .unwrap();
    sink.pause_next_lookup.store(true, Ordering::Release);
    let revoke = async {
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            sink.lookup_started.notified(),
        )
        .await
        .unwrap();
        mail::save_contact(&db, project, "revoked", changing, false)
            .await
            .unwrap();
        sink.resume_lookup.notify_one();
    };
    let marketing_draft = draft("onboarding");
    let variables = json!({});
    let (blocked, ()) = tokio::join!(
        templates::send_test(
            &db,
            &registry,
            project,
            &marketing_draft,
            changing,
            &variables
        ),
        revoke,
    );
    assert!(blocked.unwrap_err().to_string().contains("opted out"));
    assert_eq!(
        sink.requests.load(Ordering::Relaxed),
        before + 5,
        "two preflight GETs, then no POST"
    );
    assert!(
        sink.messages
            .lock()
            .unwrap()
            .iter()
            .all(|message| message["To"] != changing)
    );
    server.abort();
}
