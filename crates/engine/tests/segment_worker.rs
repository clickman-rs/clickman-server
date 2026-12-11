use chrono::{DateTime, Duration, Utc};
use clickman_protocol::Event;
use clickman_storage::{Storage, WorkerLane, sql};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

async fn fixture() -> (Storage, Uuid) {
    assert_eq!(std::env::var("CLICKMAN_TEST_OWNED").as_deref(), Ok("1"));
    let db = Storage::connect(&std::env::var("TEST_DATABASE_URL").unwrap(), 8)
        .await
        .unwrap();
    db.migrate().await.unwrap();
    let p = db
        .create_project(&format!("worker-{}", Uuid::new_v4()), "Worker QA")
        .await
        .unwrap()
        .id;
    (db, p)
}
fn event(name: &str, user: &str, at: DateTime<Utc>) -> Event {
    Event {
        message_id: Uuid::new_v4(),
        event: name.into(),
        external_id: user.into(),
        occurred_at: time::OffsetDateTime::from_unix_timestamp_nanos(
            at.timestamp_nanos_opt().unwrap().into(),
        )
        .unwrap(),
        properties: Default::default(),
        context: Default::default(),
    }
}
fn rule(key: &str, name: &str) -> Value {
    json!({"key":key,"name":key,"rule":{"kind":"event","filter":{"event":name},"range":"1h"}})
}
async fn entries(db: &Storage, segment: Uuid) -> Vec<(String, i32)> {
    db.connection().query_all_raw(sql("SELECT payload->>'externalId' AS name,ordinal FROM clickman_segment_entries WHERE published AND segment_id=$1 ORDER BY name,ordinal",vec![segment.into()])).await.unwrap().into_iter().map(|r|(r.try_get("","name").unwrap(),r.try_get("","ordinal").unwrap())).collect()
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL"]
async fn unrotated_batch_keeps_transient_entries_quiet_expiry_and_actor_reentry() {
    let (db, p) = fixture().await;
    let saved = db
        .save_segment(p, rule("active", "open"), true, false)
        .await
        .unwrap();
    let start = Utc::now() + Duration::seconds(2);
    let a = event("open", "one", start);
    let b = event("open", "one", start + Duration::hours(2));
    let input = [a, b, event("noise", "ten", start)];
    assert_eq!(db.insert_server(p, "app", &input, start).await.unwrap(), 3);
    assert_eq!(db.insert_server(p, "app", &input, start).await.unwrap(), 0);
    let status = db.segment_worker_status(p).await.unwrap();
    assert_eq!(status["pending"], 2);
    let end = start + Duration::hours(4);
    db.evaluate_segments(p, end).await.unwrap();
    assert_eq!(db.segments(p).await.unwrap()[0].members, 0);
    assert_eq!(
        entries(&db, saved.id).await,
        vec![("one".into(), 1), ("one".into(), 2)]
    );
    assert_eq!(db.evaluate_segments(p, end).await.unwrap(), 0);
    let late = event("open", "one", start - Duration::minutes(5));
    db.insert_server(p, "app", &[late], end).await.unwrap();
    assert_eq!(db.evaluate_segments(p, end).await.unwrap(), 0);
    assert_eq!(entries(&db, saved.id).await.len(), 2);
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL"]
async fn later_commit_and_redelivered_apalis_lease_cannot_skip_or_repeat_a_fact() {
    let (db, p) = fixture().await;
    let s = db
        .save_segment(p, rule("active", "open"), true, true)
        .await
        .unwrap();
    let now = Utc::now() + Duration::seconds(2);
    db.evaluate_segments(p, now).await.unwrap();
    let tx = Arc::new(db.connection().begin().await.unwrap());
    let old = db.in_transaction(tx.clone()).unwrap();
    old.insert_server(p, "app", &[event("open", "slow", now)], now)
        .await
        .unwrap();
    db.insert_server(p, "app", &[event("open", "fast", now)], now)
        .await
        .unwrap();
    db.evaluate_segments(p, now).await.unwrap();
    assert_eq!(entries(&db, s.id).await, vec![("fast".into(), 1)]);
    drop(old);
    Arc::try_unwrap(tx).unwrap().commit().await.unwrap();
    let mut first = None;
    for i in 0..4 {
        if let Some(batch) = db
            .claim_segment_batch(p, WorkerLane::Live(i), now)
            .await
            .unwrap()
        {
            first = Some(batch);
            break;
        }
    }
    let first = first.expect("late commit remains visible to a consumer");
    assert!(
        db.claim_segment_batch(p, first.lane, now)
            .await
            .unwrap()
            .is_none()
    );
    db.connection()
        .execute_raw(sql(
            "UPDATE clickman_worker_jobs SET lease_until=now()-interval '1 second' WHERE id=$1",
            vec![first.id.into()],
        ))
        .await
        .unwrap();
    let next = db
        .claim_segment_batch(p, first.lane, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.id, first.id);
    assert!(!db.process_segment_batch(first, now).await.unwrap());
    assert!(db.process_segment_batch(next, now).await.unwrap());
    assert_eq!(
        entries(&db, s.id).await,
        vec![("fast".into(), 1), ("slow".into(), 1)]
    );
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL"]
async fn archive_without_raw_inbox_seeds_rule_edits_and_rename_keeps_the_revision() {
    let (db, p) = fixture().await;
    let now = Utc::now() + Duration::minutes(4);
    db.insert_server(
        p,
        "app",
        &[event("before", "archived", now - Duration::minutes(3))],
        now - Duration::minutes(3),
    )
    .await
    .unwrap();
    db.rotate(p, now).await.unwrap();
    db.connection()
        .execute_raw(sql(
            "DELETE FROM clickman_events WHERE project_id=$1 AND rotated_at IS NOT NULL",
            vec![p.into()],
        ))
        .await
        .unwrap();
    let orig = db
        .save_segment(p, rule("active", "before"), true, true)
        .await
        .unwrap();
    db.evaluate_segments(p, now).await.unwrap();
    assert_eq!(entries(&db, orig.id).await, vec![("archived".into(), 1)]);
    let mut renamed = rule("active", "before");
    renamed["name"] = json!("renamed");
    assert_eq!(
        db.save_segment(p, renamed, true, true)
            .await
            .unwrap()
            .revision,
        orig.revision
    );
    db.save_segment(p, rule("active", "after"), true, true)
        .await
        .unwrap();
    assert_eq!(db.segments(p).await.unwrap()[0].members, 1);
    db.insert_server(p, "app", &[event("after", "live", now)], now)
        .await
        .unwrap();
    db.evaluate_segments(p, now).await.unwrap();
    assert_eq!(db.segments(p).await.unwrap()[0].members, 1);
    assert_eq!(
        entries(&db, orig.id).await,
        vec![("archived".into(), 1), ("live".into(), 1)]
    );
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL"]
async fn shadow_compares_before_cutover_and_rollback_retains_receipt_ids() {
    let (db, p) = fixture().await;
    db.set_segment_mode(p, "shadow").await.unwrap();
    let s = db
        .save_segment(p, rule("active", "open"), true, true)
        .await
        .unwrap();
    let now = Utc::now() + Duration::minutes(4);
    db.insert_server(
        p,
        "app",
        &[event("open", "one", now - Duration::minutes(3))],
        now - Duration::minutes(3),
    )
    .await
    .unwrap();
    for _ in 0..8 {
        db.segment_page(p, WorkerLane::Build, now).await.unwrap();
        for i in 0..4 {
            db.segment_page(p, WorkerLane::Live(i), now).await.unwrap();
        }
    }
    assert!(entries(&db, s.id).await.is_empty());
    assert!(db.set_segment_mode(p, "live").await.is_err());
    db.rotate(p, now).await.unwrap();
    db.evaluate_segments(p, now).await.unwrap();
    assert_eq!(db.compare_segments(p).await.unwrap()["differences"], 0);
    db.set_segment_mode(p, "live").await.unwrap();
    db.evaluate_segments(p, now).await.unwrap();
    db.set_segment_mode(p, "legacy").await.unwrap();
    db.evaluate_segments(p, now).await.unwrap();
    assert_eq!(entries(&db, s.id).await, vec![("one".into(), 1)]);
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL"]
async fn dense_actor_uses_bounded_witnesses_for_equal_time_funnel_steps_and_quiet_deadlines() {
    let (db, p) = fixture().await;
    db.save_funnel(p,json!({"key":"journey","name":"Journey","range":"1d","window":"1h","steps":[{"event":"open"},{"event":"open","where":{"format":"qa"}},{"event":"send"}]})).await.unwrap();
    let funnel=db.save_segment(p,json!({"key":"middle","name":"Middle","rule":{"kind":"funnel","funnel_key":"journey","at_step":2,"exclude_later":true}}),true,false).await.unwrap();
    let idle=db.save_segment(p,json!({"key":"idle","name":"Idle","rule":{"kind":"inactive_after","entry":{"event":"open"},"absent":{"event":"purchase"},"after":"1h","range":"1d"}}),true,false).await.unwrap();
    let simple = db
        .save_segment(p, rule("active", "open"), true, false)
        .await
        .unwrap();
    let at = Utc::now() + Duration::seconds(1);
    let mut data: Vec<_> = (0..300).map(|_| event("open", "hot", at)).collect();
    for e in &mut data {
        e.properties.insert("format".into(), json!("qa"));
    }
    data.push(event("send", "hot", at + Duration::seconds(2)));
    db.insert_server(p, "client", &data, at).await.unwrap();
    let tomorrow = at + Duration::days(2);
    db.evaluate_segments(p, tomorrow).await.unwrap();
    for segment in [funnel, idle, simple] {
        assert_eq!(
            entries(&db, segment.id).await,
            vec![("hot".into(), 1)],
            "{}",
            segment.definition.key
        );
    }
    assert!(db.segments(p).await.unwrap().iter().all(|s| s.members == 0));
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL"]
async fn bulk_refresh_coalesces_with_cron_and_an_unsatisfied_predicate_enqueues_nothing() {
    let (db, p) = fixture().await;
    db.save_segment(p,json!({"key":"filtered","name":"Filtered","rule":{"kind":"event","filter":{"event":"try","where":{"v":["kept",null]}},"range":"1h"}}),true,true).await.unwrap();
    let now = Utc::now() + Duration::seconds(1);
    let mut rejected = event("try", "ignored", now);
    rejected.properties.insert("v".into(), json!("other"));
    db.insert_server(p, "qa", &[rejected, event("noise", "ignored", now)], now)
        .await
        .unwrap();
    assert_eq!(db.segment_worker_status(p).await.unwrap()["pending"], 0);
    db.insert_server(p, "qa", &[event("try", "missing", now)], now)
        .await
        .unwrap();
    assert_eq!(db.segment_worker_status(p).await.unwrap()["pending"], 1);
    db.schedule_reports(p).await.unwrap();
    let first = db.request_analytics_refresh(p).await.unwrap();
    let second = db.request_legacy_analytics_refresh(p).await.unwrap();
    assert_eq!(first.id, second.id);
    db.evaluate_segments(p, now).await.unwrap();
    db.run_refresh(p, now).await.unwrap();
    assert_eq!(
        db.analytics_refresh(p, first.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        "completed"
    );
}
