use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use chrono::Utc;
use clickman_engine::{
    AccessKeyAuthenticator, Authenticator, Engine, Role, StandaloneAuthenticator, standard_catalog,
};
use clickman_storage::{Error, Storage, sql};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

const ROOT: &str = "clickman-catalog-root-token-32-bytes-long";
const READ: &str = "query($id:UUID!){project(id:$id){catalogs{source catalog savedAt}}}";
const SAVE: &str = "mutation($id:UUID!,$source:String!,$catalog:JSON!){saveCatalog(projectId:$id,source:$source,catalog:$catalog){source catalog savedAt}}";

async fn storage() -> Storage {
    let url = std::env::var("TEST_DATABASE_URL")
        .expect("set TEST_DATABASE_URL to a disposable PostgreSQL database");
    let storage = Storage::connect(&url, 8).await.unwrap();
    storage.migrate().await.unwrap();
    storage
}
async fn project(storage: &Storage) -> Uuid {
    storage
        .create_project(&format!("catalog-{}", Uuid::new_v4().simple()), "Catalog")
        .await
        .unwrap()
        .id
}
async fn remove(storage: &Storage, id: Uuid) {
    storage
        .connection()
        .execute_raw(sql(
            "DELETE FROM clickman_projects WHERE id=$1",
            vec![id.into()],
        ))
        .await
        .unwrap();
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../protocol/fixtures/catalog.json")).unwrap()
}
fn catalog(events: &[&str]) -> Value {
    let events: Vec<Value> = events
        .iter()
        .map(|name| json!({"name": name, "description": format!("The {name} event."), "properties": []}))
        .collect();
    json!({"version": 1, "events": events})
}
fn refusal(result: clickman_storage::Result<impl std::fmt::Debug>) -> String {
    match result {
        Err(Error::Invalid(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}
async fn graphql(
    engine: &Engine,
    token: Option<&str>,
    query: &str,
    variables: Value,
) -> (StatusCode, Value) {
    let mut request = Request::post("/graphql").header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = engine
        .router()
        .oneshot(
            request
                .body(Body::from(
                    json!({"query": query, "variables": variables}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
fn code(response: &Value) -> &str {
    response["errors"][0]["extensions"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("expected an error: {response}"))
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; run scripts/test-postgres"]
async fn catalogs_are_saved_read_back_and_invalid_ones_refused_with_their_reason() {
    let storage = storage().await;
    let p = project(&storage).await;
    let fixture = fixture();
    let before = Utc::now();
    let saved = storage
        .save_catalog(p, "desktop", fixture["catalog"].clone(), Utc::now())
        .await
        .unwrap();
    assert_eq!(saved.catalog.to_value(), fixture["catalog"]);
    storage
        .save_catalog(p, "api", catalog(&["account_created"]), Utc::now())
        .await
        .unwrap();
    let stored = storage.catalogs(p).await.unwrap();
    assert_eq!(
        stored.iter().map(|c| c.source.as_str()).collect::<Vec<_>>(),
        ["api", "desktop"]
    );
    assert_eq!(stored[1], saved);
    assert!(stored[1].saved_at >= before - chrono::Duration::seconds(1));

    for case in fixture["invalid"].as_array().unwrap() {
        let message = refusal(
            storage
                .save_catalog(p, "desktop", case["catalog"].clone(), Utc::now())
                .await,
        );
        let reason = case["reason"].as_str().unwrap();
        assert!(
            message.starts_with(&format!("{reason}: ")),
            "{}: {message}",
            case["name"]
        );
    }
    for source in ["", "  ", &"s".repeat(201)] {
        let message = refusal(
            storage
                .save_catalog(p, source, catalog(&["a"]), Utc::now())
                .await,
        );
        assert!(message.starts_with("invalid_source: "), "{message}");
    }
    let missing = refusal(
        storage
            .save_catalog(Uuid::new_v4(), "desktop", catalog(&["a"]), Utc::now())
            .await,
    );
    assert_eq!(missing, "project not found");
    // Refusals change nothing.
    assert_eq!(storage.catalogs(p).await.unwrap(), stored);

    let engine = Engine::new(storage.clone())
        .unwrap()
        .with_authenticator(Arc::new(
            StandaloneAuthenticator::new(storage.clone(), ROOT).unwrap(),
        ));
    let (status, read) = graphql(
        &engine,
        Some(ROOT),
        "query($id:UUID!){standardCatalog project(id:$id){catalogs{source catalog savedAt}}}",
        json!({"id": p}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(
        read["data"]["standardCatalog"],
        standard_catalog().to_value()
    );
    let catalogs = &read["data"]["project"]["catalogs"];
    assert_eq!(catalogs[1]["source"], "desktop");
    assert_eq!(catalogs[1]["catalog"], fixture["catalog"]);
    assert!(catalogs[1]["savedAt"].is_string());

    let (_, refused) = graphql(
        &engine,
        Some(ROOT),
        SAVE,
        json!({"id": p, "source": "desktop", "catalog": fixture["invalid"][1]["catalog"]}),
    )
    .await;
    assert_eq!(code(&refused), "BAD_USER_INPUT");
    assert!(
        refused["errors"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("invalid_name: "),
        "{refused}"
    );
    let (_, replaced) = graphql(
        &engine,
        Some(ROOT),
        SAVE,
        json!({"id": p, "source": "desktop", "catalog": catalog(&["project_created"])}),
    )
    .await;
    assert_eq!(
        replaced["data"]["saveCatalog"]["catalog"],
        catalog(&["project_created"]),
        "{replaced}"
    );
    engine
        .save_catalog(p, "desktop", fixture["catalog"].clone())
        .await
        .unwrap();
    assert_eq!(
        storage.catalogs(p).await.unwrap()[1].catalog.to_value(),
        fixture["catalog"]
    );
    remove(&storage, p).await;
    assert!(storage.catalogs(p).await.unwrap().is_empty());
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; run scripts/test-postgres"]
async fn a_catalog_cannot_drop_a_declared_funnel_step_but_undeclared_events_never_block() {
    let storage = storage().await;
    let p = project(&storage).await;
    storage
        .save_catalog(
            p,
            "desktop",
            catalog(&["export_started", "export_completed", "project_created"]),
            Utc::now(),
        )
        .await
        .unwrap();
    // `legacy_opened` was never declared by any catalog.
    storage
        .save_funnel(
            p,
            json!({"key": "exports", "name": "Exports", "steps": [
                {"event": ["legacy_opened", "project_created"]},
                {"event": "export_started"},
                {"event": "export_completed"}
            ]}),
        )
        .await
        .unwrap();

    let message = refusal(
        storage
            .save_catalog(p, "desktop", catalog(&["export_completed"]), Utc::now())
            .await,
    );
    assert_eq!(
        message,
        "catalog_breaks_funnels: export_started, project_created"
    );
    let engine = Engine::new(storage.clone()).unwrap();
    let message = refusal(
        engine
            .save_catalog(
                p,
                "desktop",
                catalog(&["project_created", "export_completed"]),
            )
            .await,
    );
    assert_eq!(message, "catalog_breaks_funnels: export_started");
    assert_eq!(
        storage.catalogs(p).await.unwrap()[0].catalog.events.len(),
        3
    );

    // Another source still declares the step, so the desktop may drop it.
    storage
        .save_catalog(p, "api", catalog(&["export_started"]), Utc::now())
        .await
        .unwrap();
    engine
        .save_catalog(
            p,
            "desktop",
            catalog(&["project_created", "export_completed"]),
        )
        .await
        .unwrap();
    let message = refusal(
        storage
            .save_catalog(p, "api", catalog(&["account_created"]), Utc::now())
            .await,
    );
    assert_eq!(message, "catalog_breaks_funnels: export_started");

    // Dropping events that are not funnel steps, or that nobody declared, is fine.
    storage
        .save_catalog(
            p,
            "api",
            catalog(&["export_started", "account_created"]),
            Utc::now(),
        )
        .await
        .unwrap();
    storage
        .save_catalog(p, "api", catalog(&["export_started"]), Utc::now())
        .await
        .unwrap();
    storage
        .save_funnel(
            p,
            json!({"key": "undeclared", "name": "Undeclared", "steps": [
                {"event": "legacy_opened"}, {"event": "legacy_closed"}
            ]}),
        )
        .await
        .unwrap();
    storage
        .save_catalog(p, "web", catalog(&["page_seen"]), Utc::now())
        .await
        .unwrap();
    storage
        .save_catalog(p, "web", catalog(&[]), Utc::now())
        .await
        .unwrap();

    // Once the funnel is gone, its steps no longer block.
    storage.delete_funnel(p, "exports").await.unwrap();
    storage
        .save_catalog(p, "api", catalog(&[]), Utc::now())
        .await
        .unwrap();
    storage
        .save_catalog(p, "desktop", catalog(&[]), Utc::now())
        .await
        .unwrap();
    remove(&storage, p).await;
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; run scripts/test-postgres"]
async fn saving_a_catalog_requires_a_project_admin_and_access_keys_suffice_for_hosts() {
    let storage = storage().await;
    let p = project(&storage).await;
    let other = project(&storage).await;
    let reader = storage
        .issue_access_key(p, "reader", Role::Reader)
        .await
        .unwrap()
        .token;
    let admin = storage
        .issue_access_key(p, "ci", Role::Admin)
        .await
        .unwrap()
        .token;
    let foreign_admin = storage
        .issue_access_key(other, "other", Role::Admin)
        .await
        .unwrap()
        .token;
    // A host that mounts the engine only for access keys: no root token.
    let engine = Engine::new(storage.clone())
        .unwrap()
        .with_authenticator(Arc::new(AccessKeyAuthenticator::new(storage.clone())));
    let variables = json!({"id": p, "source": "desktop", "catalog": fixture()["catalog"]});

    for token in [None, Some(ROOT), Some("cma_unknown")] {
        let (status, _) = graphql(&engine, token, SAVE, variables.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{token:?}");
    }
    for token in [&reader, &foreign_admin] {
        let (status, denied) = graphql(&engine, Some(token), SAVE, variables.clone()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(code(&denied), "FORBIDDEN", "{denied}");
    }
    assert!(storage.catalogs(p).await.unwrap().is_empty());

    let (status, saved) = graphql(&engine, Some(&admin), SAVE, variables.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["data"]["saveCatalog"]["source"], "desktop", "{saved}");
    let (_, read) = graphql(&engine, Some(&reader), READ, json!({"id": p})).await;
    assert_eq!(
        read["data"]["project"]["catalogs"][0]["catalog"],
        fixture()["catalog"],
        "{read}"
    );

    let headers = |token: &str| {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
        headers
    };
    let authenticator = AccessKeyAuthenticator::new(storage.clone());
    let access = authenticator
        .authenticate(&headers(&admin))
        .await
        .unwrap()
        .unwrap();
    assert!(access.can_admin(p) && !access.can_admin(other) && !access.is_root());
    assert!(
        authenticator
            .authenticate(&headers(ROOT))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        authenticator
            .authenticate(&axum::http::HeaderMap::new())
            .await
            .unwrap()
            .is_none()
    );
    remove(&storage, p).await;
    remove(&storage, other).await;
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL; run scripts/test-postgres"]
async fn catalog_saves_join_the_callers_transaction() {
    let storage = storage().await;
    let p = project(&storage).await;
    let tx = Arc::new(storage.connection().begin().await.unwrap());
    let scoped = storage.in_transaction(tx.clone()).unwrap();
    scoped
        .save_catalog(p, "desktop", catalog(&["export_started"]), Utc::now())
        .await
        .unwrap();
    assert_eq!(scoped.catalogs(p).await.unwrap().len(), 1);
    drop(scoped);
    Arc::try_unwrap(tx).unwrap().rollback().await.unwrap();
    assert!(storage.catalogs(p).await.unwrap().is_empty());

    let tx = Arc::new(storage.connection().begin().await.unwrap());
    let scoped = storage.in_transaction(tx.clone()).unwrap();
    scoped
        .save_catalog(p, "desktop", catalog(&["export_started"]), Utc::now())
        .await
        .unwrap();
    drop(scoped);
    Arc::try_unwrap(tx).unwrap().commit().await.unwrap();
    assert_eq!(storage.catalogs(p).await.unwrap().len(), 1);
    remove(&storage, p).await;
}
