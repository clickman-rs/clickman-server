# Embedding ClickMan in an Axum application

Use the engine when your application already owns authentication, routing, and scheduling. The [standalone quick start](../README.md) needs no host integration. This guide explains mounting, authorization, trusted tracking, and transactions supplied by the host.

## Mount the engine

```rust
let storage = clickman_storage::Storage::connect(database_url, 10).await?;
storage.migrate().await?;
let engine = clickman_engine::Engine::new(storage)?
    .with_authenticator(std::sync::Arc::new(host_authenticator));
let app = axum::Router::new().nest("/analytics", engine.router());
```

The host implements `Authenticator` and returns `Access::project(id, Role::Reader)`, `Access::project(id, Role::Admin)`, a collection of project roles, or instance-level `Access::root()`. Engine construction denies dashboard access until an authenticator is installed. The host owns users, sessions and its application router. The engine starts no listener, scheduler or migrations implicitly. See the [runnable embedding example](../crates/engine/examples/embedded.rs): `cargo run -p clickman-engine --example embedded`.

Use `engine.router_with_dashboard("apps/web/dist")` to include the built
standalone application. Build it for the chosen mount first:

```sh
CLICKMAN_BASE_PATH=/analytics pnpm build
cargo run --locked -p clickman-engine --example embedded
```

Mount with `Router::new().nest("/analytics/", engine.router_with_dashboard("apps/web/dist"))`
and open `/analytics/`. The Axum mount needs the trailing slash. SvelteKit uses
the configured base for absolute assets, client routes and `/analytics/graphql`;
the static fallback also handles direct project URLs. `VITE_CLICKMAN_GRAPHQL_ENDPOINT`
can override that endpoint at build time. The bootstrap is emitted as an external
script so a host CSP can use `script-src 'self'` without allowing inline scripts.
The example accepts `CLICKMAN_BIND`, defaulting to `127.0.0.1:4131`.

## Import the workspace into a Svelte host

Use [the dashboard package](../packages/dashboard/README.md) when your host
already has a Svelte shell. Pass its `ClickmanWorkspace` an authenticated Cachebay
client, a `ClickmanRoute`, and `onnavigate`. The host owns the session, client
disposal, request cancellation and URL mapping. The package supplies the same
reports, funnels and management screens as the standalone application.

Import `@clickman/dashboard/styles.css`; it ships compiled Tailwind styles with
prefixed utilities and scoped defaults, without global Preflight. Host-specific
theme variables are documented in the package README. The component has no
SvelteKit router dependency, so it also works in a plain Svelte application.

Ferment uses `/admin/api/analytics/graphql` through its existing session-owned
analytics client. This executes the same Clickman schema with the host's
transaction and project roles. No iframe, separate token login, new GraphQL
schema or duplicate dashboard is required. Its SDK source keys authenticate
`/analytics/v1/batch`. The current Ferment host does not install an authenticator
on the raw `/analytics/graphql` route: project access keys can be managed through
the staff schema, but Bearer requests to the raw route return 401. To serve the
standalone token-login application from a host, configure its authenticator as
shown above; mounting the router alone does not enable that workflow.

The [stdio MCP bridge](MCP.md) can also use an existing authorized host GraphQL
endpoint. Configure its member cookie and exact public Origin; it preserves the
host's scope and transaction policy on every operation. It neither installs an
authenticator on the raw engine route nor creates project-key access for a
session-only host.

## Declare the host's events

A host that tracks its own events can save their [catalog](PROTOCOL.md#event-catalog)
at startup. Like `track`, this expects the host to authorize the project:

```rust
let catalog: serde_json::Value = serde_json::from_str(include_str!("catalog.json"))?;
engine.save_catalog(project_id, "api", catalog).await?;
```

`Engine::save_catalog(project, source, catalog)` validates and replaces the
source's catalog with the current time, exactly as the `saveCatalog` mutation.
It returns `clickman_storage::Error::Invalid` with a message that starts with
the reason code, for example `catalog_breaks_funnels: export_started` when a
deploy would stop declaring a funnel step. The engine re-exports the typed
model (`Catalog`, `CatalogEvent`, `CatalogProperty`, `PropertyType`,
`CatalogError`, `CatalogReason`, `SavedCatalog`) and the standard events
(`standard_catalog()`, `STANDARD_EVENTS_JSON`).

To let CI save the catalogs of the host's other sources through the mounted
`/graphql`, install `AccessKeyAuthenticator`. It accepts project access keys
only (no root token, no host sessions), so a project admin key can call
`saveCatalog` and a reader key can read `Project.catalogs`:

```rust
let engine = clickman_engine::Engine::new(storage.clone())?.with_authenticator(
    std::sync::Arc::new(clickman_engine::AccessKeyAuthenticator::new(storage)),
);
```

Without an authenticator the engine keeps denying `/graphql`.

## Jobs and host transactions

Start a dedicated worker process with its own bounded database pool. Run `engine.jobs().run_project_worker(project_id)` for one host project or `engine.jobs().run_worker()` for the instance. Register the same host actions as the API. The HTTP process retains event intake and the account SSE listener. Trusted server-side events go through the same validation and sanitization as device batches:

```rust
let mut event = clickman_engine::TrackingEvent::new(
    "subscription_started", user_id, serde_json::json!({"product": "yearly"}),
);
event.message_id = operation_id; // stable across host retries
engine.track(project_id, "api", event).await?;
```

This method expects the host to authorize `project_id`; the `track` convenience method owns its transaction. A host can instead bind the normal storage operations to an existing SeaORM PostgreSQL transaction:

```rust
use sea_orm::TransactionTrait;

let tx = std::sync::Arc::new(database.begin().await?);
// Authorize and lock the host actor using this same transaction.
let storage = clickman_storage::Storage::from_transaction(tx.clone())?;
let mut response = engine.schema().execute(request.data(storage).data(access)).await;
let tx = std::sync::Arc::try_unwrap(tx)
    .map_err(|_| anyhow::anyhow!("request retained its transaction"))?;
if response.errors.is_empty() {
    tx.commit().await?;
} else {
    tx.rollback().await?;
    response.data = async_graphql::Value::Null;
}
```

The caller owns commit, rollback and database/request deadlines. Request data overrides the engine's normal pool-backed storage. Storage methods that begin transactions use savepoints, so their internal commits cannot publish before the caller commits. Run transaction-opening operations sequentially and drop every scoped storage clone and unfinished operation before unwrapping the `Arc`. Dropping the last uncommitted transaction owner uses SeaORM rollback. `Storage::close` closes a pool-backed storage; it returns an error for a transaction view. `Storage::connection()` exposes `ConnectionTrait` and `TransactionTrait` rather than the concrete pool type, so operations cannot escape the supplied transaction.

## Campaigns and authenticated releases

Register host actions in `clickman_campaigns::actions::Registry` and pass the registry to `Engine::with_actions` in each API and worker process. A descriptor supplies a stable key, title, JSON Schema and whether the action requires a confirmed host trigger. An action whose result is immediately visible to the account can override `Action::interactive` to use the reserved consumer. The shared dashboard renders these fields and the server validates them on save and execution. Only project administrators can configure or run campaigns. Host events enter through `campaigns::host_event`; use a stable event UUID across retries and an opaque recipient ID. Public analytics source keys can enroll a recipient or run a step with `event:<event name>`. Tracked and confirmed events have independent receipt IDs. A tracked event with the same name as a host event cannot execute a trusted action. A segment entry uses `segment:<uuid>`. A step using `entry` inherits the campaign enrollment trigger. Its delay is measured from that trigger.

Register product-specific labels with `Registry::set_project_events(project, events)`. The Events tab and campaign editors use the same project catalog. In Segments, an event rule with `confirmed: true` reads matching host receipts, including accounts with analytics disabled. Tracked events remain the default for existing segment definitions. Campaigns and Templates have independent editors. Creating a template or segment inside a step selects the saved resource and preserves the parent draft.

A campaign selects an entry segment, a public event or a confirmed event and may cap lifetime enrollment. Set `first_occurrence` to enroll only on the first occurrence of the selected event. The optional `eligible_after` list requires at least one listed event to have occurred by enrollment time. ClickMan serializes admission and writes membership and first-step jobs together. Closing enrollment keeps previously enrolled recipients eligible. Pause suspends execution, including timed jobs. A second campaign can be selected as a required audience at execution while keeping timers relative to the original event. Each step has a stable key, trigger, optional prerequisite, delay, condition and per-recipient frequency. Its ordered `actions` array contains named actions or message deliveries. Each action has a stable `id`. Use `after` for a successful earlier action of the same step, and `requires` with `requires_action` for an action in an earlier step. Independent actions have separate jobs and receipts. A retry retains its operation ID. Dispatchers must use this ID to deduplicate external side effects.

Email templates select a project stream and store the sender, reply address, subject, plain text and optional HTML. The stream maps to a provider stream and declares its marketing or transactional class. Implement `mail::EmailAdapter` to list streams, check addresses, send rendered releases and parse provider receipts. Register it in the action registry for API and worker. A host can implement `MailChannel` to resolve private addresses, consent and template variables immediately before submission. Standalone operators can register these addresses and marketing permission through `setEmailContact`. Stored credentials use the storage encryption key. An environment-supplied token makes the project credential read-only. In-app templates carry text, optional title and an allowlisted button. Each release stores the rendered version. The host should reconcile an uncertain email submission through provider receipts before attempting another send.

Create an `in_app::Inbox` from the serving connection pool, run its `listen()` once per process, and mount `inbox.router(sessions)` below the host's app-session path. The `AppSessions` implementation returns the authenticated project and recipient. `GET /releases` streams named SSE events with the ID and data. `POST /releases/{id}/shown` acknowledges a visible frame. Both routes require that same app identity. Clients reconnect to replay outstanding releases. Multiple devices may see a release before its first acknowledgement.

### HTML delivery and preview

Run [migration 015](../migrations/015_compiled_templates.sql) before switching the API and workers. Every channel keeps its editable source in `definition`. Only changes to that source create a template version.

Development databases that already applied the unreleased 015 from `5e0a479` need to roll back that one migration with the old migrator first. This drops only the preview cache. Databases on 014 upgrade directly.

The optional `compiled` JSONB object holds server-prepared fields shared by all recipients of that version. For example, a message with static HTML and personalized text can store `{"compiler_version":1,"html":"<b>Welcome</b>"}`. Plain text needs no copy. HTML containing Liquid is prepared after substitution for each recipient. Preview values never enter the cache. When a field is missing or the compiler version differs, delivery prepares it from the source. Existing rows need no backfill.

Test sends prepare the current draft without saving it. Both test and campaign deliveries bound output size, inline local style rules without file or HTTP loaders and filter markup, URLs and inline styles. Email preserves a conservative subset of responsive rules with simple selectors and values. In-app messages use a fragment with no injected background or padding. Use plain text for the fallback.

The dashboard previews ordinary drafts immediately in an isolated frame. Liquid previews use the server with the selected trigger's sample values. JSON5 comments and trailing commas are accepted in the editor and only a JSON object is sent. Sample values do not change which variables a campaign supplies. A test send exercises final preparation in the target client.

### Test a template

A project administrator can use **Templates → Send test** with an unsaved draft and the same Liquid variables used in the preview. The browser remembers the last successful destination for that project. The GraphQL mutation `sendTestMessageTemplate(projectId, definition, email, variables)` also returns success once the provider accepts the email or ClickMan queues the in-app message.

Email uses the template's configured stream, From and Reply-To. An operator can supply one QA mailbox directly. ClickMan uses the mailbox portion of an address with a display name for contact matching, consent, stream suppressions and delivery. A known marketing refusal or local stream suppression stops a test before contacting the provider. In-app tests require exactly one account for the email. Standalone projects provision it with `setEmailContact`; embedded hosts resolve it through `MailChannel::test_recipient`. Delivery uses the same account-scoped subscription and shown receipt as a campaign message. A test does not create campaign membership or action runs.

In-app definitions accept `presentation` (`modal` or `notification`) and an optional Liquid `html` body. Always supply `text` for plain-text clients and accessibility. New templates default to Modal in the dashboard. Omitting the field preserves legacy notification behavior. Liquid conditions see the original variable values. HTML output escapes interpolated text, including when it contains an ampersand or a quote. Each rendered field may contain up to 128 KiB. After a minute of inactivity the built-in SSE route sends a `reconnect` event and closes the stream so the next request authenticates the session again.

The workspace returns default test variables by channel in `samples.email` and `samples.in_app`. A test can use additional sample values. Binding a template to a campaign, editing a bound template and activating a campaign all check the variables available to its steps, including conditional branches. All steps can reference `externalId`, `campaign` and `step`. In-app and standalone email steps triggered by segment entry can also use the published segment entry fields, including `segment.key`, `enteredAt` and `ordinal`. For embedded email, the host supplies its additional variables through `MailChannel::sample` and `recipient`. Raw tracked event properties stay in analytics.
