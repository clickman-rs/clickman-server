# Projects, storage, and background processing

This guide describes project isolation, access keys, event storage, maintenance, and delivery to external destinations. Start with the [README](../README.md) to run the API and worker.

## Projects and access

Every event, dictionary, chunk, activity map, report, funnel, event catalog, source key, access key and delivery entry belongs to a project. Composite foreign keys prevent cross-project dictionary references. Message IDs are deduplicated **within a project**, so two projects may independently receive the same message. Report and funnel GraphQL IDs include their project, keeping Cachebay identities separate. The projects query returns a Relay connection containing all accessible projects.

Standalone authentication has an instance admin token from the environment and database-backed project reader/admin tokens. Project access tokens are stored as SHA-256 digests and returned once. Source write keys authenticate by digest and can also have an encrypted copy for project administrators. Revocation clears the copy and preserves the key identity for historical events. Project admins administer their project; creating projects requires the instance token. Source write keys can only ingest events and cannot open GraphQL. An embedding application can supply its own user accounts and login provider. The standalone service uses access tokens and does not require those integrations.

SDKs use the unchanged [v1 batch protocol](PROTOCOL.md). The server derives the project from the write key; callers cannot choose another project in a batch. The independent repositories are `clickman-swift`, `clickman-kotlin` and `clickman-rust`; each contains its own contract fixtures and durable queue implementation. An SDK endpoint may include the engine mount, such as `https://example.com/analytics`.

## Event catalogs

`clickman_catalogs` stores one [event catalog](PROTOCOL.md#event-catalog) per
project and source, keyed by `(project_id, source)` and deleted with the
project. `MetadataStore::save_catalog(project, source, catalog, now)` (also
available on `Storage`) validates the JSON with `clickman_protocol::Catalog::parse`,
then replaces the source's catalog as a whole and records `saved_at`;
`catalogs(project)` returns every source's catalog ordered by source. Sources
follow the write key rule (1..200 bytes, not blank). Refusals are
`Error::Invalid` messages that start with a reason code: the catalog reasons of
`protocol/fixtures/catalog.json`, `invalid_source`, and
`catalog_breaks_funnels: <events>`.

The funnel guard runs under the project row lock that funnel saves take. It
compares the event names declared by all of the project's catalogs before and
after the save; a name that disappears and is a step event (including an
alternative) of a saved funnel refuses the save and is listed in the message.
Events no catalog declared before never block, so funnels over undeclared or
legacy events keep working. Funnel and segment saves do not consult catalogs.
Stored catalogs are read back by shape only, so a later rule (for example a new
standard event) does not make an existing catalog unreadable. Both methods use
the supplied connection, so `Storage::in_transaction` and `from_transaction`
views save within the caller's transaction (as a savepoint). Rolling back the
migration refuses while catalogs are stored.

## Storage and jobs

Ordinary project, key, funnel, destination and report operations use SeaORM
entities. Authorized project lists and optional report-key selection filter in
PostgreSQL before loading tenant metadata or result JSON. Native SQL remains
where PostgreSQL-specific behavior is the storage contract: row/advisory locks,
set-based inbox rotation, JSON rule guards/revisions, identity merges, bitmaps,
chunk cursors and durable outbox updates. These operations all use the supplied
connection or caller transaction; entity CRUD does not acquire an independent
pool while holding that transaction.

With the PostgreSQL adapter, events rotate into up to 4096-event chunks: delta-encoded UTC times, actor IDs and property columns, encoded as MessagePack and Zstandard. Changing property keys and large values produce smaller chunks to bound the column matrix before allocation. PostgreSQL stores the payload externally without recompressing it. Activity uses 366-bit annual maps. Reports include DAU/WAU/MAU, exact D1/D7/D30 cohort retention, distinct users per event, ordered funnels, median transition times and property breakdowns. The literal `*` contributes event counts without a distinct actor. Browser `anon:<UUID>` visitors count as distinct actors and can later be linked to an opaque account ID.

Rotation claims pages of unrotated rows and commits chunk and activity updates together. A project-scoped archive lock serializes rotation with competing archive writes. Ingestion and confirmed receipts can proceed during rotation. PostgreSQL reports read a consistent snapshot. Publication checks a revision that changes on erasure, identity merge and funnel edits. ClickHouse reports also hold a shared archive lock during native reads. Erasure and ingestion coordinate on the project row.

Destinations have a durable outbox. A failed page keeps raw events and records a persistent retry deadline. Delivery is at least once: a network success followed by process death can resend the page. The Mixpanel adapter supplies stable `$insert_id` values. Credentials are environment references scoped to a project: `CLICKMAN_<PROJECT_UUID_WITHOUT_HYPHENS_UPPERCASE>_MIXPANEL_USERNAME` and `CLICKMAN_<PROJECT_UUID_WITHOUT_HYPHENS_UPPERCASE>_MIXPANEL_SECRET`. The UI supplies these names. Set them on the worker (or embedded host); project admins cannot reference other projects' or the host's secrets. Custom embedded destinations implement `clickman_destinations::Dispatcher`. Adding a destination backfills retained raw events. Removing it releases its retention hold. The cron tick is ephemeral; all unfinished work and retry state are in PostgreSQL and are recovered on startup.

Retention deletes complete months per project. Erasure deletes raw events and pending delivery entries, rewrites affected chunks, clears activity and leaves an actor tombstone. Cached reports are invalidated; they are recomputed on the next cycle. Future events for that external ID create a new actor. Already-forwarded data must be erased at its destination.

The ClickHouse adapter retains PostgreSQL as its metadata/inbox store and writes
native deduplicated analytics rows before acknowledging the inbox. Its retention
and erasure use synchronous native mutations. Identity-family erasure and pending
segment entries/webhook payloads are included in both modes. See
[platform architecture](PLATFORM.md) for adapter, segment and webhook contracts.


### Campaigns

The campaign definition stores its entry rule, eligibility, steps and ordered actions in JSONB. The campaign row keeps its state, lifetime limit and occupied count. Admission locks this row and inserts the participant and first action runs in one transaction. Closing admission preserves the cohort for later steps.

`clickman_campaign_members` joins campaigns to recipients. Each row in `clickman_campaign_action_runs` carries the stable execution ID, prerequisite, due time and retry state for one action. `clickman_message_deliveries` links a campaign message to its action run and template version. A test in-app delivery stores the rendered draft for its recipient with both references empty. Privacy erasure removes contacts, test deliveries, campaign memberships and their dependent runs/deliveries for the identity family in the chosen project. It preserves the campaign’s lifetime occupied count. In-app tests share the erasure lock from recipient lookup through insertion. In-app acknowledgment has an indexed timestamp. Provider receipt timestamps live in JSONB.

Public events, authenticated host facts and segment entries are identified by project, origin and message UUID in `clickman_events`. Matching events receive a campaign sequence. After rotation, the normal deduplication window and any outstanding destination deliveries, an event used by a campaign retains its identity and time. Its raw properties and context are discarded. A new destination starts from retained raw events.

### Segment worker

The standalone binary and embedded hosts use the same Apalis consumers. PostgreSQL owns the durable fact inbox, batch IDs, eight-second leases, revision cursors, deadlines and transition outbox for both analytics adapters. The HTTP response commits the raw event and relevant work together. Public tracking and authenticated host receipts have separate keys. Rule edits register event names and property predicates. A funnel registers dependencies for every step.

The worker stores dependencies in `clickman_segment_dependencies`, source coverage in `clickman_segment_sources`, indexed actor facts in `clickman_segment_facts` and resumable work in `clickman_worker_jobs`. Membership revisions share `clickman_segment_members`. A transition in `clickman_segment_entries` can publish to a webhook or a campaign.

The live consumers partition work across four actor shards. They claim up to 128 facts or 64 due timers per page. A rebuild visits up to 128 canonical actors per page. A rule's previous membership remains visible until the new revision is ready. On restart, the next worker resumes the cursor or reclaims the same batch ID. Ordinary event rules can extend an active member's deadline directly from the incoming batch. High-volume identities use indexed witness queries and bounded time pages. Each live transition has a unique ordinal per segment, revision and actor. The publisher also checks this key against previous releases before creating deliveries.

The ingestion limit applies before acknowledgment. When a public source has at least 2,048 relevant facts waiting over 30 seconds, a batch that adds segment work receives HTTP 429. The whole batch can be retried with the original message IDs. The source still accepts duplicates and new events whose properties fall outside its segment rules. Other sources have their own limit. The Segments screen shows pending work, the oldest acceptance time, rebuilds and exhausted retries. Retrying retains the same batch ID. Cron and manual report refreshes share one outstanding job per project.

New projects publish in live mode. Upgraded projects initially use shadow mode. The former evaluator publishes while the worker computes candidate membership and timers. Run the following commands against the selected ClickMan database with the same adapter settings as the API.

```sh
clickman-worker compare-segments "$PROJECT_ID"
clickman-worker segment-mode "$PROJECT_ID" live
clickman-worker segment-mode "$PROJECT_ID" legacy
clickman-worker segment-mode "$PROJECT_ID" shadow
```

Before cutover, use Refresh and compare the result for a settled time window. The comparison reports both member counts, differing actor/segment pairs, pending facts and outstanding builds. Switching from shadow to live requires a settled, matching result. A mode lock serializes both publishers. Cutover discards shadow-only transition intents and preserves committed delivery IDs. To roll back, let outstanding transitions drain, then select legacy. Select shadow to begin another comparison.
