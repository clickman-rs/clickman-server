use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{DbBackend, Statement};

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(Initial),
            Box::new(ProjectNamespaces),
            Box::new(Identities),
            Box::new(Segments),
            Box::new(ActorActivity),
            Box::new(WriteKeyCopies),
            Box::new(Catalogs),
            Box::new(Campaigns),
            Box::new(WebhookLeases),
            Box::new(EmailStreams),
            Box::new(SegmentWorker),
            Box::new(CompiledTemplates),
        ]
    }
}

struct CompiledTemplates;
impl MigrationName for CompiledTemplates {
    fn name(&self) -> &str {
        "m20261214_000016_compiled_templates"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for CompiledTemplates {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../015_compiled_templates.sql"))
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("ALTER TABLE clickman_message_templates DROP COLUMN compiled")
            .await?;
        Ok(())
    }
}

struct SegmentWorker;
impl MigrationName for SegmentWorker {
    fn name(&self) -> &str {
        "m20261211_000015_segment_worker"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for SegmentWorker {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../014_segment_worker.sql"))
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared("DO $$ BEGIN IF EXISTS(SELECT FROM clickman_worker_jobs) OR EXISTS(SELECT FROM clickman_segment_members WHERE candidate) OR EXISTS(SELECT FROM clickman_segment_entries WHERE NOT published) THEN RAISE EXCEPTION 'segment work must drain before downgrade'; END IF; END $$;
          DROP TRIGGER segment_track ON clickman_events; DROP TRIGGER report_funnel_changed ON clickman_funnels; DROP TRIGGER report_identity_changed ON clickman_actors;
          DROP TRIGGER segment_dependency_removed ON clickman_segment_dependencies;
          DROP FUNCTION clickman_retire_segment_source(),clickman_invalidate_report(),clickman_segment_track(),clickman_capture_segment_facts(uuid,boolean,jsonb,boolean),clickman_event_fields(jsonb,jsonb),clickman_matches_steps(jsonb,jsonb),clickman_lane_ready(uuid,text,timestamptz);
          DROP TABLE clickman_worker_jobs,clickman_segment_facts,clickman_segment_dependencies,clickman_segment_sources;
          DROP TRIGGER campaign_entry_published ON clickman_segment_entries; DROP TRIGGER campaign_segment_entry ON clickman_segment_entries;
          ALTER TABLE clickman_segment_members DROP COLUMN candidate CASCADE,DROP COLUMN due_at, ADD PRIMARY KEY(project_id,segment_id,actor_id);
          ALTER TABLE clickman_segment_entries DROP COLUMN published,DROP COLUMN qualified_at,DROP COLUMN bulk,
            DROP CONSTRAINT clickman_segment_entries_project_id_segment_id_fkey,DROP CONSTRAINT clickman_segment_entries_project_id_actor_id_fkey,
            ADD FOREIGN KEY(project_id,segment_id,actor_id) REFERENCES clickman_segment_members(project_id,segment_id,actor_id) ON DELETE CASCADE;
          CREATE TRIGGER campaign_segment_entry AFTER INSERT ON clickman_segment_entries FOR EACH ROW EXECUTE FUNCTION clickman_campaign_segment_entry();
          DROP INDEX clickman_archive_chunks,clickman_raw_segment_seed;
          ALTER TABLE clickman_chunks DROP COLUMN segment_indexed; ALTER TABLE clickman_segments DROP COLUMN ready_revision;
          ALTER TABLE clickman_projects DROP COLUMN report_revision; UPDATE clickman_projects SET settings=settings-'segment_mode'").await?;
        Ok(())
    }
}

struct EmailStreams;
impl MigrationName for EmailStreams {
    fn name(&self) -> &str {
        "m20261210_000014_email_streams"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for EmailStreams {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../013_email_streams.sql"))
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared("DO $$ BEGIN IF EXISTS(SELECT FROM clickman_mail_streams) OR EXISTS(SELECT FROM clickman_mail_connections) OR EXISTS(SELECT FROM clickman_mail_contacts) THEN RAISE EXCEPTION 'mail configuration is in use'; END IF; END $$;
            DROP TABLE clickman_mail_contacts,clickman_mail_suppressions,clickman_mail_bindings,clickman_mail_streams,clickman_mail_connections").await?;
        Ok(())
    }
}

struct WebhookLeases;
impl MigrationName for WebhookLeases {
    fn name(&self) -> &str {
        "m20261210_000009_webhook_leases"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for WebhookLeases {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("ALTER TABLE clickman_webhook_deliveries ADD COLUMN lease uuid")
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("ALTER TABLE clickman_webhook_deliveries DROP COLUMN lease")
            .await?;
        Ok(())
    }
}

struct Campaigns;
impl MigrationName for Campaigns {
    fn name(&self) -> &str {
        "m20261210_000008_campaigns"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for Campaigns {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../007_campaigns.sql"))
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager.get_connection().execute_unprepared("DROP TRIGGER campaign_segment_entry ON clickman_segment_entries;
          DROP FUNCTION clickman_campaign_segment_entry(); DROP TRIGGER campaign_enqueue ON clickman_events;
          DROP FUNCTION clickman_enqueue_events(),clickman_campaign_uses(jsonb,text);
          DROP TABLE clickman_message_deliveries,clickman_campaign_action_runs,clickman_campaign_members,clickman_message_templates,clickman_campaigns;
          DROP FUNCTION clickman_notify_release(); DROP SEQUENCE clickman_event_order;
          ALTER TABLE clickman_deliveries DROP COLUMN event_origin CASCADE;
          DELETE FROM clickman_events WHERE origin<>'event' OR properties IS NULL;
          DROP INDEX clickman_events_rotation, clickman_events_expiry;
          ALTER TABLE clickman_events ALTER COLUMN properties SET NOT NULL;
          CREATE INDEX clickman_events_rotation ON clickman_events(project_id,received_at,message_id) WHERE rotated_at IS NULL;
          CREATE INDEX clickman_events_expiry ON clickman_events(project_id,received_at) WHERE rotated_at IS NOT NULL;
          ALTER TABLE clickman_events DROP COLUMN campaign_pending, DROP COLUMN campaign_seq, DROP COLUMN origin CASCADE,
            ADD PRIMARY KEY(project_id,message_id);
          ALTER TABLE clickman_deliveries ADD FOREIGN KEY(project_id,message_id) REFERENCES clickman_events(project_id,message_id) ON DELETE CASCADE").await?;
        Ok(())
    }
}

struct Catalogs;
impl MigrationName for Catalogs {
    fn name(&self) -> &str {
        "m20261126_000007_catalogs"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for Catalogs {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../006_catalogs.sql"))
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared("LOCK TABLE clickman_catalogs IN ACCESS EXCLUSIVE MODE")
            .await?;
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT EXISTS(SELECT 1 FROM clickman_catalogs) AS populated",
            ))
            .await?
            .expect("catalog count");
        if row.try_get::<bool>("", "populated")? {
            return Err(DbErr::Custom(
                "event catalogs must be erased before rollback".into(),
            ));
        }
        db.execute_unprepared("DROP TABLE clickman_catalogs")
            .await?;
        Ok(())
    }
}

struct WriteKeyCopies;
impl MigrationName for WriteKeyCopies {
    fn name(&self) -> &str {
        "m20261123_000006_write_key_copies"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for WriteKeyCopies {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("ALTER TABLE clickman_write_keys ADD COLUMN sealed_token bytea")
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared("LOCK TABLE clickman_write_keys IN ACCESS EXCLUSIVE MODE")
            .await?;
        let row = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT EXISTS(SELECT 1 FROM clickman_write_keys WHERE sealed_token IS NOT NULL) AS copies"
        )).await?.expect("write key copy count");
        if row.try_get::<bool>("", "copies")? {
            return Err(DbErr::Custom(
                "stored write key copies must be cleared before rollback".into(),
            ));
        }
        db.execute_unprepared("ALTER TABLE clickman_write_keys DROP COLUMN sealed_token")
            .await?;
        Ok(())
    }
}

struct Initial;
struct ActorActivity;
impl MigrationName for ActorActivity {
    fn name(&self) -> &str {
        "m20261013_000005_actor_activity"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for ActorActivity {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../005_actor_activity.sql"))
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared("LOCK TABLE clickman_actors IN ACCESS EXCLUSIVE MODE")
            .await?;
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT EXISTS(SELECT 1 FROM clickman_actors WHERE NOT has_events) AS placeholders",
            ))
            .await?
            .expect("actor activity count");
        if row.try_get::<bool>("", "placeholders")? {
            return Err(DbErr::Custom(
                "identity-only actors must be erased before rolling back activity markers".into(),
            ));
        }
        db.execute_unprepared("ALTER TABLE clickman_actors DROP COLUMN has_events")
            .await?;
        Ok(())
    }
}
struct Segments;
impl MigrationName for Segments {
    fn name(&self) -> &str {
        "m20261013_000004_segments"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for Segments {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../004_segments.sql"))
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared("LOCK TABLE clickman_segments IN ACCESS EXCLUSIVE MODE")
            .await?;
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT EXISTS(SELECT 1 FROM clickman_segments) AS populated",
            ))
            .await?
            .expect("segment count");
        if row.try_get::<bool>("", "populated")? {
            return Err(DbErr::Custom(
                "segments and delivery history must be erased before rollback".into(),
            ));
        }
        db.execute_unprepared("DROP TABLE clickman_webhook_deliveries, clickman_webhooks, clickman_segment_entries, clickman_segment_members, clickman_segments")
            .await?;
        Ok(())
    }
}
struct Identities;
impl MigrationName for Identities {
    fn name(&self) -> &str {
        "m20261013_000003_identities"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for Identities {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../003_identities.sql"))
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("LOCK TABLE clickman_actors IN ACCESS EXCLUSIVE MODE")
            .await?;
        let row=manager.get_connection().query_one_raw(Statement::from_string(DbBackend::Postgres,"SELECT EXISTS(SELECT 1 FROM clickman_actors WHERE merged_into_id IS NOT NULL) AS linked")).await?.expect("identity count");
        if row.try_get::<bool>("", "linked")? {
            return Err(DbErr::Custom(
                "linked identities must be erased before rolling back identity support".into(),
            ));
        }
        manager
            .get_connection()
            .execute_unprepared("ALTER TABLE clickman_actors DROP COLUMN merged_into_id")
            .await?;
        Ok(())
    }
}

struct ProjectNamespaces;
impl MigrationName for ProjectNamespaces {
    fn name(&self) -> &str {
        "m20261013_000002_project_namespaces"
    }
}
#[async_trait::async_trait]
impl MigrationTrait for ProjectNamespaces {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../002_project_namespaces.sql"))
            .await?;
        Ok(())
    }
    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared("LOCK TABLE clickman_projects IN ACCESS EXCLUSIVE MODE")
            .await?;
        let populated = manager
            .get_connection()
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT EXISTS(SELECT 1 FROM clickman_projects WHERE namespace<>'') AS populated",
            ))
            .await?
            .expect("namespace count");
        if populated.try_get::<bool>("", "populated")? {
            return Err(DbErr::Custom(
                "remove namespaced projects before rolling back project namespaces".into(),
            ));
        }
        manager.get_connection().execute_unprepared("ALTER TABLE clickman_projects DROP CONSTRAINT clickman_projects_namespace_slug_key; ALTER TABLE clickman_projects DROP COLUMN namespace; ALTER TABLE clickman_projects ADD CONSTRAINT clickman_projects_slug_key UNIQUE(slug)").await?;
        Ok(())
    }
}

impl MigrationName for Initial {
    fn name(&self) -> &str {
        "m20261009_000001_initial"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for Initial {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(include_str!("../001_initial.sql"))
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        for table in [
            "deliveries",
            "destinations",
            "reports",
            "funnels",
            "daily_counts",
            "actor_days",
            "chunks",
            "actors",
            "keys",
            "event_names",
            "events",
            "access_keys",
            "write_keys",
            "projects",
        ] {
            manager
                .get_connection()
                .execute_unprepared(&format!("DROP TABLE clickman_{table}"))
                .await?;
        }
        Ok(())
    }
}
