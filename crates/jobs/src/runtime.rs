use super::Jobs;
use apalis::prelude::{Data, Request, RequestStream, TaskId, WorkerBuilder, WorkerFactoryFn};
use apalis_cron::Schedule;
use chrono::Utc;
use clickman_storage::{Error, Result, SegmentBatch, WorkKind, WorkerLane};
use std::{str::FromStr, time::Duration};
use tokio::time::Instant;
use uuid::Uuid;

#[derive(Clone, Copy, Debug)]
enum Lane {
    Live(i32),
    Build,
    Refresh,
    Campaign,
    Interactive,
    Maintenance,
}
#[derive(Clone, Copy, Debug)]
struct Page {
    project: Uuid,
    lane: Lane,
    batch: Option<SegmentBatch>,
}

async fn perform(page: Page, jobs: Data<Jobs>) {
    let now = Utc::now();
    let p = page.project;
    let result = match page.lane {
        Lane::Interactive => {
            clickman_campaigns::worker::tick_interactive(&jobs.storage, &jobs.registry, p, now)
                .await
                .map(|_| ())
        }
        Lane::Campaign => jobs.campaign_tick(p, now).await.map(|_| ()),
        Lane::Maintenance => {
            async {
                jobs.storage.schedule_reports(p).await?;
                jobs.deliver(p, now).await?;
                jobs.deliver_webhooks(p, now).await?;
                Ok(())
            }
            .await
        }
        Lane::Refresh => jobs.storage.run_refresh(p, now).await.map(|_| ()),
        Lane::Live(_) | Lane::Build => {
            let batch = page
                .batch
                .expect("segment consumer receives a claimed page");
            match jobs.storage.process_segment_batch(batch, now).await {
                Ok(_) => Ok(()),
                Err(error) => {
                    tracing::error!(project=%p,job=%batch.id,%error,"segment batch failed");
                    jobs.storage.fail_segment_batch(batch).await
                }
            }
        }
    };
    if let Err(error) = result {
        tracing::error!(project=%p,lane=?page.lane,%error,"ClickMan worker page failed");
    }
}

impl Jobs {
    pub async fn run_worker(&self) -> Result<()> {
        self.run_lanes(None).await
    }
    pub async fn run_project_worker(&self, p: Uuid) -> Result<()> {
        self.run_lanes(Some(p)).await
    }

    fn requests(
        &self,
        scope: Option<Uuid>,
        lanes: Vec<Lane>,
        interval: Duration,
        cron: Schedule,
    ) -> RequestStream<Request<Page, ()>> {
        let jobs = self.clone();
        Box::pin(async_stream::stream! {
            let mut due = Instant::now();
            loop {
                tokio::time::sleep_until(due).await;
                let now=Utc::now();
                let maintenance=matches!(lanes[0],Lane::Maintenance);
                let delay=if maintenance {
                    cron.after(&now).next().and_then(|t|(t-now).to_std().ok()).unwrap_or(interval)
                } else {interval};
                due=Instant::now()+delay;
                let kind=match lanes[0] {
                    Lane::Live(first)=>WorkKind::Events(first,first+2),
                    Lane::Build=>WorkKind::Build,
                    Lane::Refresh=>WorkKind::Reports,
                    Lane::Campaign|Lane::Interactive=>WorkKind::Campaign,
                    Lane::Maintenance=>WorkKind::Maintenance,
                };
                let projects=match jobs.storage.runnable_projects(scope,kind,now).await{
                    Ok(projects)=>projects,
                    Err(error)=>{tracing::error!(%error,"cannot enumerate worker projects");continue;}
                };
                let mut segment_work=false;
                for project in projects {
                    for &lane in &lanes {
                        let segment_lane=match lane {
                            Lane::Live(shard)=>Some(WorkerLane::Live(shard)),
                            Lane::Build=>Some(WorkerLane::Build),
                            _=>None,
                        };
                        let batch=if let Some(segment_lane)=segment_lane {
                            match jobs.storage.claim_segment_batch(project,segment_lane,Utc::now()).await {
                                Ok(Some(batch))=>{segment_work=true;Some(batch)}
                                Ok(None)=>continue,
                                Err(error)=>{tracing::error!(%project,%error,"cannot lease segment batch");continue;}
                            }
                        } else {None};
                        let id=batch.map_or_else(Uuid::now_v7,|b|b.id);
                        let mut request=Request::new(Page{project,lane,batch});
                        request.parts.task_id=TaskId::from_str(&ulid::Ulid::from(id.as_u128()).to_string()).expect("valid ULID");
                        yield Ok(Some(request));
                    }
                }
                // Rotate through every eligible project before claiming a second page.
                if segment_work {
                    // Give event admission time between bulk scans. Live actor pages
                    // keep their shorter interval for interactive messages.
                    let pause_ms = if matches!(lanes[0], Lane::Build) { 45 } else { 15 };
                    due = Instant::now() + Duration::from_millis(pause_ms);
                }
            }
        })
    }
    async fn run_lanes(&self, scope: Option<Uuid>) -> Result<()> {
        let cron = Schedule::from_str(
            &std::env::var("CLICKMAN_MAINTENANCE_CRON").unwrap_or_else(|_| "0 * * * * *".into()),
        )
        .map_err(|e| Error::Invalid(format!("invalid maintenance cron: {e}")))?;
        // Each Apalis consumer has one in-flight page. Campaigns have a reserved
        // consumer; bulk reads and archive imports cannot take that slot.
        let run = |name: &str, lanes: Vec<Lane>, interval: Duration| {
            let source = self.requests(scope, lanes, interval, cron.clone());
            WorkerBuilder::new(name)
                .data(self.clone())
                .backend(source)
                .build_fn(perform)
                .run()
        };
        tokio::select! {
            _=run("segment-even",vec![Lane::Live(0),Lane::Live(2)],Duration::from_millis(180))=>{},
            _=run("segment-odd",vec![Lane::Live(1),Lane::Live(3)],Duration::from_millis(180))=>{},
            _=run("segment-rebuild",vec![Lane::Build],Duration::from_millis(120))=>{},
            _=run("reports",vec![Lane::Refresh],Duration::from_millis(300))=>{},
            _=run("interactive-actions",vec![Lane::Interactive],Duration::from_millis(180))=>{},
            _=run("campaigns",vec![Lane::Campaign],Duration::from_millis(250))=>{},
            _=run("maintenance",vec![Lane::Maintenance],Duration::from_secs(60))=>{},
        }
        Err(Error::Invalid("ClickMan worker stopped".into()))
    }
}
