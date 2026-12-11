//! App-session routes. The embedding host resolves both fields of the audience.
use async_trait::async_trait;
use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use clickman_storage::sql;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::watch;
use uuid::Uuid;

pub type Audience = (Uuid, String);
#[async_trait]
pub trait AppSessions: Send + Sync {
    async fn audience(&self, headers: &HeaderMap) -> Result<Audience, StatusCode>;
}
type Signals = Arc<Mutex<HashMap<Audience, Weak<watch::Sender<()>>>>>;
#[derive(Clone)]
pub struct Inbox {
    db: DatabaseConnection,
    signals: Signals,
}
impl Inbox {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            signals: Default::default(),
        }
    }
    pub fn router(&self, sessions: Arc<dyn AppSessions>) -> Router {
        Router::new()
            .route("/releases", get(subscribe))
            .route("/releases/{id}/shown", post(shown))
            .with_state((self.clone(), sessions))
    }
    /// Run once per serving process. Cancel this future during shutdown.
    pub async fn listen(&self) {
        loop {
            if let Err(error) = self.listen_once().await {
                tracing::warn!(%error,"release listener reconnecting");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    async fn listen_once(&self) -> Result<(), sqlx::Error> {
        let mut listener =
            sqlx::postgres::PgListener::connect_with(self.db.get_postgres_connection_pool())
                .await?;
        listener.listen("clickman_release").await?;
        self.signals
            .lock()
            .expect("subscription map")
            .retain(|_, weak| {
                if let Some(sender) = weak.upgrade() {
                    sender.send_replace(());
                    true
                } else {
                    false
                }
            });
        while let Some(notification) = listener.try_recv().await? {
            if let Ok(audience) = serde_json::from_str::<Audience>(notification.payload())
                && let Some(sender) = self
                    .signals
                    .lock()
                    .expect("subscription map")
                    .get(&audience)
                    .and_then(Weak::upgrade)
            {
                sender.send_replace(());
            }
        }
        Ok(())
    }
}
struct Subscription {
    key: Audience,
    sender: Arc<watch::Sender<()>>,
    signals: Signals,
}
impl Subscription {
    fn new(inbox: &Inbox, key: Audience) -> Self {
        let mut signals = inbox.signals.lock().expect("subscription map");
        let sender = signals
            .get(&key)
            .and_then(Weak::upgrade)
            .unwrap_or_else(|| {
                let sender = Arc::new(watch::channel(()).0);
                signals.insert(key.clone(), Arc::downgrade(&sender));
                sender
            });
        Self {
            key,
            sender,
            signals: inbox.signals.clone(),
        }
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        let mut map = self.signals.lock().expect("subscription map");
        if Arc::strong_count(&self.sender) == 1 {
            map.remove(&self.key);
        }
    }
}
type Routes = (Inbox, Arc<dyn AppSessions>);
async fn subscribe(
    State((inbox, sessions)): State<Routes>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let audience = sessions.audience(&headers).await?;
    let subscription = Subscription::new(&inbox, audience.clone());
    let mut wake = subscription.sender.subscribe();
    let stream = async_stream::stream! {
        let _subscription=subscription;
        loop {
            let mut after_time = None::<chrono::DateTime<chrono::Utc>>;
            let mut after_sequence = 0_i64;
            loop {
                if sessions.audience(&headers).await.as_ref()!=Ok(&audience){return}
                let rows=match inbox.db.query_all_raw(sql("SELECT id,data,created_at,sequence FROM clickman_message_deliveries WHERE project_id=$1 AND recipient=$2 AND type='in_app'
                    AND shown_at IS NULL AND ($3::timestamptz IS NULL OR (created_at,sequence)>($3,$4))
                    ORDER BY created_at,sequence LIMIT 32",
                    vec![audience.0.into(),audience.1.clone().into(),after_time.into(),after_sequence.into()])).await{
                    Ok(rows)=>rows,Err(error)=>{tracing::error!(%error,"release backlog unavailable");return}
                };
                let len=rows.len();
                for row in rows{
                    let (Ok(id),Ok(data))=(row.try_get::<Uuid>("","id"),row.try_get::<Value>("","data"))else{return};
                    let (Ok(stamp), Ok(sequence)) = (row.try_get("", "created_at"), row.try_get("", "sequence")) else {return};
                    after_time = Some(stamp);
                    after_sequence = sequence;
                    yield Ok::<Event,Infallible>(Event::default().event("release").id(id.to_string()).data(json!({"id":id,"data":data}).to_string()));
                }
                if len<32{break}
            }
            // Periodically end idle streams to revalidate credentials and
            // bound their lifetime during graceful server shutdown.
            match tokio::time::timeout(Duration::from_secs(60), wake.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => break,
                Err(_) => {
                    yield Ok(Event::default().event("reconnect").data("{}"));
                    break;
                }
            }
        }
    };
    Ok(Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response())
}
async fn shown(
    State((inbox, sessions)): State<Routes>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, StatusCode> {
    let (project, recipient) = sessions.audience(&headers).await?;
    let changed = inbox
        .db
        .execute_raw(sql(
            "UPDATE clickman_message_deliveries SET shown_at=COALESCE(shown_at,current_timestamp)
        WHERE project_id=$1 AND recipient=$2 AND id=$3 AND type='in_app'",
            vec![project.into(), recipient.into(), id.into()],
        ))
        .await
        .map_err(|e| {
            tracing::error!(%e,"cannot acknowledge shown release");
            StatusCode::SERVICE_UNAVAILABLE
        })?;
    if changed.rows_affected() == 0 {
        Err(StatusCode::NOT_FOUND)
    } else {
        Ok(StatusCode::NO_CONTENT)
    }
}
