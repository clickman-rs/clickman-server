use clickman_migrations::Migrator;
use sea_orm_migration::{
    MigratorTrait,
    sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement},
};
use uuid::Uuid;

async fn owned_database() -> DatabaseConnection {
    assert_eq!(std::env::var("CLICKMAN_TEST_OWNED").as_deref(), Ok("1"));
    let base = std::env::var("TEST_DATABASE_URL").expect("use scripts/test-platform");
    let name = format!("clickman_migration_{}", Uuid::new_v4().simple());
    let owner = Database::connect(&base).await.unwrap();
    owner
        .execute_unprepared(&format!("CREATE DATABASE {name}"))
        .await
        .unwrap();
    let (server, _) = base.rsplit_once('/').unwrap();
    owner.close().await.unwrap();
    // The runner destroys the entire owned cluster, including this isolated database.
    Database::connect(format!("{server}/{name}")).await.unwrap()
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn campaign_upgrade_preserves_a_pending_legacy_delivery_without_backfilling_actions() {
    let db = owned_database().await;
    Migrator::up(&db, Some(7)).await.unwrap();
    let (project, segment, entry, hook, job) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    db.execute_unprepared(&format!("INSERT INTO clickman_projects(id,slug,name,settings) VALUES('{project}','upgrade','Upgrade','{{}}');
        INSERT INTO clickman_actors(id,project_id,external_id,first_seen_on) VALUES(1,'{project}','existing',current_date);
        INSERT INTO clickman_segments(id,project_id,key,definition) VALUES('{segment}','{project}','existing','{{}}');
        INSERT INTO clickman_segment_members(project_id,segment_id,actor_id,present,entries,revision,entered_at,evaluated_at) VALUES('{project}','{segment}',1,true,1,1,now(),now());
        INSERT INTO clickman_segment_entries(id,project_id,segment_id,actor_id,ordinal,revision,payload,created_at) VALUES('{entry}','{project}','{segment}',1,1,1,'{{\"externalId\":\"existing\"}}',now());
        INSERT INTO clickman_webhooks(id,project_id,segment_id,name,kind,config) VALUES('{hook}','{project}','{segment}','legacy','webhook','{{}}');
        INSERT INTO clickman_webhook_deliveries(id,project_id,webhook_id,entry_id,status,attempts,last_status,next_attempt_at) VALUES('{job}','{project}','{hook}','{entry}','pending',3,503,'2030-01-01Z')")).await.unwrap();
    Migrator::up(&db, None).await.unwrap();
    let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,"SELECT attempts,last_status, (lease IS NULL AND next_attempt_at='2030-01-01Z' AND status='pending') AS retry, (SELECT count(*) FROM clickman_events WHERE campaign_pending) AS events, (SELECT count(*) FROM clickman_campaign_action_runs) AS jobs FROM clickman_webhook_deliveries WHERE id=$1 AND entry_id=$2 AND webhook_id=$3",[job.into(),entry.into(),hook.into()])).await.unwrap().unwrap();
    assert_eq!(row.try_get::<i32>("", "attempts").unwrap(), 3);
    assert_eq!(row.try_get::<i32>("", "last_status").unwrap(), 503);
    assert!(row.try_get::<bool>("", "retry").unwrap());
    assert_eq!(
        row.try_get::<i64>("", "events").unwrap() + row.try_get::<i64>("", "jobs").unwrap(),
        0
    );
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn upgrading_and_rolling_back_compiled_templates_preserves_existing_versions() {
    let db = owned_database().await;
    Migrator::up(&db, Some(11)).await.unwrap(); // through 014_segment_worker
    let project = Uuid::new_v4();
    db.execute_unprepared(&format!(
        "INSERT INTO clickman_projects(id,slug,name,settings) VALUES('{project}','test','Test','{{}}');
         INSERT INTO clickman_message_templates(project_id,key,version,channel,definition,created_at)
         VALUES('{project}','welcome',1,'in_app',jsonb_build_object('type','in_app','text','Hello'),now())"
    ))
    .await
    .unwrap();
    for _ in 0..2 {
        Migrator::up(&db, Some(1)).await.unwrap();
        let result = db
            .execute_unprepared(
                "UPDATE clickman_message_templates SET compiled=jsonb_build_object('compiler_version',1)
                 WHERE compiled IS NULL AND definition->>'text'='Hello' AND version=1",
            )
            .await
            .unwrap();
        assert_eq!(result.rows_affected(), 1);
        Migrator::down(&db, Some(1)).await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires owned PostgreSQL; use scripts/test-platform"]
async fn empty_schema_can_migrate_down_and_up_repeatedly() {
    let db = owned_database().await;
    for _ in 0..2 {
        Migrator::up(&db, None).await.unwrap();
        assert_eq!(
            Migrator::get_applied_migrations(&db).await.unwrap().len(),
            Migrator::migrations().len()
        );
        Migrator::down(&db, None).await.unwrap();
        assert!(
            Migrator::get_applied_migrations(&db)
                .await
                .unwrap()
                .is_empty()
        );
    }
    Migrator::up(&db, None).await.unwrap();
    db.close().await.unwrap();
}
