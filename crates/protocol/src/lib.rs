//! The ClickMan wire protocol (docs/PROTOCOL.md): batch validation, flattening
//! of properties and context, the sanitizer that keeps personal data out of
//! storage, and event catalog validation. Shared by the ingest server and the
//! device core.

mod batch;
pub mod catalog;
mod flatten;
mod sanitize;

pub use batch::{BatchError, Event, Limits, Normalized, Reason, Rejection, normalize};
pub use catalog::{
    Catalog, CatalogError, CatalogEvent, CatalogProperty, CatalogReason, PropertyType,
    STANDARD_EVENTS_JSON, is_standard_event, standard_catalog,
};
pub use flatten::{MAX_DEPTH, MAX_STRING_CHARS, flatten};
pub use sanitize::{DEFAULT_FRAGMENTS, FILTERED, Sanitizer};

/// The protocol version this crate speaks, the `v1` of `POST /v1/batch`.
pub const PROTOCOL_VERSION: u32 = 1;
