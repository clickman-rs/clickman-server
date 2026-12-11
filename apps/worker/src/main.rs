use anyhow::{Context, Result};
use clickman_engine::Engine;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "clickman=info,apalis=info".into()),
        )
        .init();
    let url = std::env::var("DATABASE_URL").context("DATABASE_URL is required")?;
    let storage = clickman_storage::Storage::connect(&url, 6)
        .await?
        .with_analytics_adapter(clickman_storage::adapters::from_environment()?);
    let storage = match std::env::var("CLICKMAN_WRITE_KEY_ENCRYPTION_KEY")
        .or_else(|_| std::env::var("CLICKMAN_ADMIN_TOKEN"))
    {
        Ok(secret) => storage.with_write_key_secret(secret.as_bytes())?,
        Err(std::env::VarError::NotPresent) => storage,
        Err(error) => return Err(error.into()),
    };
    storage.migrate().await?;
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        match args.as_slice() {
            [cmd, project] if cmd == "compare-segments" => {
                println!("{}", storage.compare_segments(project.parse()?).await?)
            }
            [cmd, project, mode] if cmd == "segment-mode" => {
                storage.set_segment_mode(project.parse()?, mode).await?
            }
            _ => anyhow::bail!(
                "usage: clickman-worker [compare-segments PROJECT | segment-mode PROJECT legacy|shadow|live]"
            ),
        }
        return Ok(());
    }
    let sender = clickman_destinations::WebhookSender::default().allow_private_networks(
        std::env::var("CLICKMAN_ALLOW_PRIVATE_WEBHOOKS").as_deref() == Ok("1"),
    );
    let engine = Engine::new(storage)?
        .with_standalone_mail()?
        .with_webhook_sender(sender);
    tokio::select! { result=engine.jobs().run_worker()=>result?, _=clickman_engine::shutdown_signal()=>{} }
    Ok(())
}
