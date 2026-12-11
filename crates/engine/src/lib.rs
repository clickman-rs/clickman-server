mod auth;
pub mod body;
mod catalog;
mod http;
pub mod in_app;
mod limiter;
mod track;

use axum::Router;
use clickman_destinations::{Dispatcher, Mixpanel};
use clickman_graphql::ClickmanSchema;
use clickman_jobs::Jobs;
use clickman_storage::{Result, Storage};
use std::sync::Arc;

pub use auth::{AccessKeyAuthenticator, Authenticator, StandaloneAuthenticator};
pub use clickman_campaigns as campaigns;
pub use clickman_graphql::DeferredAnalyticsRefresh;
pub use clickman_protocol::{
    Catalog, CatalogError, CatalogEvent, CatalogProperty, CatalogReason, PropertyType,
    STANDARD_EVENTS_JSON, standard_catalog,
};
pub use clickman_storage::{Access, Role, SavedCatalog};
pub use http::{HTTP_ROUTES, request_ip};
pub use track::TrackingEvent;

#[derive(Clone)]
pub struct Engine {
    storage: Storage,
    schema: ClickmanSchema,
    jobs: Jobs,
    authenticator: Arc<dyn Authenticator>,
    limiter: Arc<limiter::RateLimiter>,
    trust_proxy_headers: bool,
}

pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler");
        tokio::select! {_=tokio::signal::ctrl_c()=>{},_=term.recv()=>{}}
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

impl Engine {
    pub fn new(storage: Storage) -> Result<Self> {
        let dispatcher =
            Arc::new(Mixpanel::new().map_err(|e| clickman_storage::Error::Invalid(e.to_string()))?);
        Ok(Self {
            schema: clickman_graphql::schema(storage.clone()),
            jobs: Jobs::new(storage.clone(), dispatcher),
            storage,
            authenticator: Arc::new(auth::Deny),
            limiter: Arc::new(limiter::RateLimiter::default()),
            trust_proxy_headers: false,
        })
    }
    /// Environment-supplied Postmark secrets belong to one named standalone project.
    pub fn with_standalone_mail(self) -> clickman_storage::Result<Self> {
        let token = std::env::var("CLICKMAN_POSTMARK_API_KEY").ok();
        let webhook_secret = std::env::var("CLICKMAN_POSTMARK_WEBHOOK_SECRET").ok();
        if token.is_none() && webhook_secret.is_none() {
            return Ok(self);
        }
        if token.as_ref().is_some_and(|key| key.trim().is_empty())
            || webhook_secret.as_ref().is_some_and(|s| s.len() < 16)
        {
            return Err(clickman_storage::Error::Invalid(
                "invalid Postmark configuration".into(),
            ));
        }
        let p = std::env::var("CLICKMAN_POSTMARK_PROJECT_ID")
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| {
                clickman_storage::Error::Invalid(
                    "set CLICKMAN_POSTMARK_PROJECT_ID for supplied email credentials".into(),
                )
            })?;
        let mut registry = self.jobs.registry().clone();
        registry.adapters.configure(
            p,
            "postmark",
            campaigns::mail::ProjectSecrets {
                token,
                webhook_secret,
            },
        );
        Ok(self.with_actions(registry))
    }
    pub fn with_authenticator(mut self, authenticator: Arc<dyn Authenticator>) -> Self {
        self.authenticator = authenticator;
        self
    }
    pub fn with_actions(mut self, registry: campaigns::actions::Registry) -> Self {
        self.schema =
            clickman_graphql::schema_with_registry(self.storage.clone(), registry.clone());
        self.jobs = self.jobs.with_registry(registry);
        self
    }
    pub fn with_dispatcher(mut self, dispatcher: Arc<dyn Dispatcher>) -> Self {
        self.jobs = self.jobs.with_dispatcher(dispatcher);
        self
    }
    pub fn with_webhook_sender(mut self, sender: clickman_destinations::WebhookSender) -> Self {
        self.jobs = self.jobs.with_webhook_sender(sender);
        self
    }
    /// Enable only when a trusted reverse proxy overwrites X-Forwarded-For.
    pub fn trust_proxy_headers(mut self, trust: bool) -> Self {
        self.trust_proxy_headers = trust;
        self
    }
    pub fn storage(&self) -> &Storage {
        &self.storage
    }
    pub fn schema(&self) -> &ClickmanSchema {
        &self.schema
    }
    pub fn jobs(&self) -> &Jobs {
        &self.jobs
    }
    pub fn router(&self) -> Router {
        http::router(self.clone())
    }
    pub fn router_with_dashboard(&self, web_dir: impl AsRef<std::path::Path>) -> Router {
        let dir = web_dir.as_ref();
        self.router().fallback_service(
            tower_http::services::ServeDir::new(dir)
                .fallback(tower_http::services::ServeFile::new(dir.join("index.html"))),
        )
    }
}
