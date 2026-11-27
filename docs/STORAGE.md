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

Rotation processes unrotated rows and marks them atomically with the chunk and activity updates, rather than advancing a receive-time cursor. This includes late commits and supports retry after failure. Project row locks serialize rotations, erasure, report refresh and delivery. Ingest takes a shared project lock, so erasure cannot race an unfinished ingest transaction.

Destinations have a durable outbox. A failed page keeps raw events and records a persistent retry deadline. Delivery is at least once: a network success followed by process death can resend the page. The Mixpanel adapter supplies stable `$insert_id` values. Credentials are environment references scoped to a project: `CLICKMAN_<PROJECT_UUID_WITHOUT_HYPHENS_UPPERCASE>_MIXPANEL_USERNAME` and `CLICKMAN_<PROJECT_UUID_WITHOUT_HYPHENS_UPPERCASE>_MIXPANEL_SECRET`. The UI supplies these names. Set them on the worker (or embedded host); project admins cannot reference other projects' or the host's secrets. Custom embedded destinations implement `clickman_destinations::Dispatcher`. Adding a destination backfills retained raw events. Removing it releases its retention hold. The cron tick is ephemeral; all unfinished work and retry state are in PostgreSQL and are recovered on startup.

Retention deletes complete months per project. Erasure deletes raw events and pending delivery entries, rewrites affected chunks, clears activity and leaves an actor tombstone. Cached reports are invalidated; they are recomputed on the next cycle. Future events for that external ID create a new actor. Already-forwarded data must be erased at its destination.

The ClickHouse adapter retains PostgreSQL as its metadata/inbox store and writes
native deduplicated analytics rows before acknowledging the inbox. Its retention
and erasure use synchronous native mutations. Identity-family erasure and pending
segment entries/webhook payloads are included in both modes. See
[platform architecture](PLATFORM.md) for adapter, segment and webhook contracts.
