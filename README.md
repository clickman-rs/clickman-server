# ClickMan server

ClickMan is an open-source analytics engine with PostgreSQL and ClickHouse
analytics adapters. PostgreSQL holds transactional project metadata and the
durable ingestion inbox in both modes. It receives browser, Swift, Kotlin and
Rust events and provides activity, retention, funnels, segments, webhooks and
an event catalog of what each source declares it tracks.

Run the API and background worker as separate processes, or embed the engine
in an existing Axum application. The standalone dashboard is a SvelteKit static
SPA consuming the reusable `@clickman/dashboard` Svelte package. Node is needed
to build it; the Rust server serves production assets.

## Run locally

You need the pinned Rust toolchain, Node 22, pnpm 10.29.2, PostgreSQL 14 or later,
and Python 3 for the token-generation command below. The Rust version is selected
by [rust-toolchain.toml](rust-toolchain.toml).

From the repository root, create a database, build the dashboard, and start the API:

```sh
createdb clickman
export DATABASE_URL=postgres://localhost/clickman
export CLICKMAN_ADMIN_TOKEN="$(python3 -c 'import secrets; print(secrets.token_urlsafe(48))')"
pnpm install --frozen-lockfile
pnpm build
cargo run --locked -p clickman-api
```

Open `http://127.0.0.1:4132`, sign in with `CLICKMAN_ADMIN_TOKEN`, and create a
project. In Settings, issue a source write key for each SDK integration. The API
applies database migrations before serving requests.

In another terminal, set the same `DATABASE_URL` and start the worker:

```sh
export DATABASE_URL=postgres://localhost/clickman
cargo run --locked -p clickman-worker
```

The Apalis worker consumes accepted events and due segment timers from PostgreSQL.
It evaluates the affected rules for each canonical user before analytics rotation.
A separate consumer handles interactive campaign actions and in-app releases.
The maintenance schedule rotates analytics, refreshes reports and delivers destination
pages. The defaults are two minutes before rotation and seven days for raw inbox
deduplication. Both segment checkpoints and delivery receipts survive a restart.
Existing projects start the new segment engine in shadow mode. The cutover commands
and comparison criteria are in [Storage and jobs](docs/STORAGE.md#segment-worker).


[.env.example](.env.example) lists process configuration. Set those variables in
the process environment; the file is a reference template. `clickman-api migrate`
applies migrations without serving HTTP, and `clickman-api schema` prints the
GraphQL contract without a database connection.

## Connect an SDK

The server accepts the [v1 batch protocol](docs/PROTOCOL.md) at `POST /v1/batch`.
In Settings, **Issue replacement** creates a second working key for the same source. Ship it to clients before revoking the old key. Revoked keys stay in the source’s collapsed history. **Show key** retrieves an active ingestion token for a project administrator. **Restore copy** verifies a previously issued token against its digest. Project access tokens are shown only at issuance.

The API encrypts ingestion tokens with a key derived from `CLICKMAN_WRITE_KEY_ENCRYPTION_KEY` (at least 32 bytes), or from `CLICKMAN_ADMIN_TOKEN` when the dedicated secret is absent. Keep the secret stable across releases. Changing it preserves ingestion and requires restoring copies from known tokens or issuing replacements. Embedded hosts enable this with `Storage::with_write_key_secret` and retain it in transaction-scoped storage through `in_transaction`.

A source write key chooses the project and authorizes ingestion only; it cannot
open the dashboard or GraphQL API.

Use the server's base URL as the SDK endpoint. For a standalone deployment, that
might be `https://analytics.example.com`; for an embedded engine, it might be
`https://example.com/analytics`. The client appends `/v1/batch`.

The separate `clickman-swift`, `clickman-kotlin`, and `clickman-rust` repositories
contain the native clients and their local protocol fixtures.
The `clickman-js` repository contains the browser SDK with consent control,
IndexedDB persistence and anonymous visitor linking. Its packed archive and
browser bundles can be distributed directly; npm publication is deferred.

## Declare events

Applications declare their events in code and each SDK exports the declaration
as a JSON [event catalog](docs/PROTOCOL.md#event-catalog): event names,
descriptions, property types and whether each property is required. The wire
format of events does not change. Save one catalog per source, for example from
CI on every release, with a project admin access key:

```sh
jq -n --arg id "$CLICKMAN_PROJECT_ID" --arg source desktop --slurpfile catalog catalog.json \
  '{query: "mutation($id: UUID!, $source: String!, $catalog: JSON!) { saveCatalog(projectId: $id, source: $source, catalog: $catalog) { savedAt } }",
    variables: {id: $id, source: $source, catalog: $catalog[0]}}' |
  curl -fsS https://analytics.example.com/graphql \
    -H "Authorization: Bearer $CLICKMAN_ACCESS_KEY" -H 'Content-Type: application/json' --data @- |
  jq -e '.errors == null'
```

A save replaces the source's previous catalog. The engine accepts GraphQL
request bodies up to 1 MiB, which bounds a catalog uploaded this way. A refused
catalog is a GraphQL `BAD_USER_INPUT` error whose message starts with the reason
code of [`catalog.json`](protocol/fixtures/catalog.json), such as
`invalid_name:` or `standard_event:`. The server also refuses
`catalog_breaks_funnels: <events>` when the save would leave a step event of a
saved funnel undeclared although a catalog of the project declared it before;
events no catalog ever declared are never blocked. The dashboard's **Events** page lists the standard events the
SDKs record themselves and every declared event per source, copies them as
Markdown for testers, and flags events seen in the last 30 days that no catalog
declares. Embedded hosts can save their own catalog with
`Engine::save_catalog` ([embedding guide](docs/EMBEDDING.md#declare-the-hosts-events)).

## Embed in your application

The engine starts no listener, scheduler, or migrations implicitly. Your host
supplies authentication, runs maintenance, and chooses its transaction boundary.
The [embedding guide](docs/EMBEDDING.md) includes mounting examples and explains
how to use a host-owned SeaORM transaction.

Try the [runnable example](crates/engine/examples/embedded.rs) with the same
`DATABASE_URL` and `CLICKMAN_ADMIN_TOKEN`:

```sh
CLICKMAN_BASE_PATH=/analytics pnpm build
cargo run --locked -p clickman-engine --example embedded
```

The example serves its dashboard at `http://127.0.0.1:4131/analytics/`. Keep the
trailing slash on the Axum mount and dashboard entry URL. Build-time
`CLICKMAN_BASE_PATH` sets the asset, routing and default GraphQL prefix. Direct
links to `/analytics/projects/<id>/retention` work through the static fallback.
Rebuild without that variable to serve the standalone dashboard at the root.

Svelte hosts can instead import [the dashboard package](packages/dashboard/README.md)
and supply their own Cachebay client and navigation callback. Ferment uses this
mode with its existing session-authorized analytics endpoint; its admin shell
owns authentication and routing.

## Documentation

| Guide                                             | Use it for                                                                          |
| ------------------------------------------------- | ----------------------------------------------------------------------------------- |
| [Wire protocol](docs/PROTOCOL.md)                 | Event fields, normalization, sanitization, limits, retries, and event catalogs.     |
| [Embedding](docs/EMBEDDING.md)                    | Host authentication, routing, tracking, scheduling, and transactions.               |
| [Storage and jobs](docs/STORAGE.md)               | Project access, compression, reports, retention, erasure, and destination delivery. |
| [Protocol fixtures](protocol/README.md)           | The canonical contract shared by the three SDKs.                                    |
| [Dashboard package](packages/dashboard/README.md) | Public Svelte API, client ownership, styles and release checks.                     |
| [Platform architecture](docs/PLATFORM.md)         | Adapters, browser identities, segments, webhooks and SaaS boundaries.               |
| [MCP server](docs/MCP.md)                         | Authenticated stdio tools for reports, funnels and segments.                        |

## Workspace

| Path                      | Responsibility                                                                           |
| ------------------------- | ---------------------------------------------------------------------------------------- |
| `crates/protocol`         | v1 parsing, flattening, limits, sanitization and event catalog validation                |
| `crates/analytics`        | column codec, activity/retention calculation and funnels                                 |
| `crates/storage`          | PostgreSQL metadata/inbox, analytics adapters, identity/segment/delivery state           |
| `crates/destinations`     | delivery interface, Mixpanel adapter and signed webhook sender                           |
| `crates/jobs`             | rotation, retention, reports and delivery orchestration                                  |
| `crates/graphql`          | async-graphql schema and project authorization                                           |
| `crates/engine`           | embeddable Axum router, authentication and trusted tracking                              |
| `crates/mcp`, `apps/mcp`  | typed MCP tools and stdio executable over an existing authenticated GraphQL host         |
| `apps/api`, `apps/worker` | deployable Rust binaries                                                                 |
| `apps/web`                | SvelteKit static standalone host: auth, client, layout and routes                        |
| `packages/dashboard`      | shared Svelte workspace, internal components, operations/types and compiled Tailwind CSS |
| `schema/schema.graphql`   | generated backend/frontend contract                                                      |
| `migrations`              | versioned SeaORM migration crate and PostgreSQL schema                                   |
| `deploy`                  | Docker image and PostgreSQL/API/worker Compose definition                                |

`pnpm generate` re-exports the Rust schema and regenerates TypeScript documents/types. Commit both outputs when the contract changes. This command does not need PostgreSQL. SDK queue fixtures are a separate versioned wire contract in `protocol/`.

## Develop and test

Run `pnpm dev` alongside the API for frontend development. Vite proxies
`/graphql` to port 4132; set `CLICKMAN_PROXY_TARGET` for another API address.
The production API serves `apps/web/dist`; `VITE_CLICKMAN_GRAPHQL_ENDPOINT`
can override the dashboard endpoint at build time.

```sh
cargo fmt --all --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
scripts/test-platform --clickhouse
pnpm check
pnpm format:check
pnpm --filter @clickman/dashboard test
pnpm --filter @clickman/web test:unit
pnpm test:package
pnpm build
createdb clickman_test
TEST_DATABASE_URL=postgres://localhost/clickman_test scripts/test-postgres
TEST_DATABASE_URL=postgres://localhost/clickman_test scripts/test-clients
```

The PostgreSQL suite verifies tenant isolation, key revocation, two-worker rotation, partial-chunk topping, sparse-property chunk splitting, late commits, transaction rollback, erasure, retention, funnel filters, durable delivery retry and router embedding. Those tests are explicitly ignored in the database-free suite and enabled by `test-postgres`. `test-clients` builds the three SDK E2E drivers from sibling repositories (`CLICKMAN_SDK_ROOT` overrides their parent), starts its own API, verifies live/offline/restart histories and checks the resulting reports. Use a disposable database; integration projects remain available there for inspection.

Browser tests exercise project creation, source-key issuance, settings, live
ingest/reports, funnels, direct links/history, delayed project/session responses,
reader permissions, invalid tokens, locked mutation drafts and mobile layout.
The runner owns and removes a disposable PostgreSQL cluster and chooses unused
API/database ports; it does not read a development database URL:

```sh
pnpm --filter @clickman/web exec playwright install chromium
pnpm test:browser
pnpm test:browser --embedded
```

Set `CLICKMAN_POSTGRES_BIN` to a PostgreSQL server bin directory if it is not on
PATH. Set `PLAYWRIGHT_CHROME=1` to use installed Google Chrome. To target your
own disposable test server, run `pnpm --filter @clickman/web test:e2e` with
`CLICKMAN_TEST_URL` (including any prefix/trailing slash) and
`CLICKMAN_TEST_ADMIN_TOKEN`.

`scripts/test-platform` creates and removes its own PostgreSQL cluster. With
`--clickhouse`, it also owns a ClickHouse 26.9 container and runs both adapters'
conformance tests. Docker is required for that mode. It never reads the
application `DATABASE_URL`. See [platform acceptance](docs/DASHBOARD.md) for
results and the limits of the local comparison benchmark.

## Deploy

Build the image with `docker build -f deploy/Dockerfile -t clickman-server:local .`. Copy `deploy/.env.example` to `deploy/.env`, set the database password/URL and instance token, then run `docker compose --env-file deploy/.env -f deploy/compose.yaml up --build -d`. Add project destination credential variables to the worker environment when enabling Mixpanel. The published port binds to loopback for a host-owned HTTPS reverse proxy.

The Docker image contains the API, worker, MCP executable and built dashboard. The Compose file
also starts PostgreSQL and binds the published API port to loopback. Put your
HTTPS reverse proxy in front of it; keep deployment credentials outside Git.

## License

[MIT](LICENSE).
