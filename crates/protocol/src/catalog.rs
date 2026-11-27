//! The event catalog of docs/PROTOCOL.md: the events a source tracks, with the
//! meaning, type and presence of every property. SDKs export it; the server
//! validates it on upload. Events on the wire do not change.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fmt;
use std::sync::OnceLock;

/// The catalog format version this crate reads.
pub const CATALOG_VERSION: u64 = 1;
pub const MAX_CATALOG_EVENTS: usize = 1000;
pub const MAX_CATALOG_PROPERTIES: usize = 128;
pub const MAX_EVENT_NAME_CHARS: usize = 200;
pub const MAX_PROPERTY_NAME_CHARS: usize = 128;
pub const MAX_DESCRIPTION_CHARS: usize = 1000;
pub const MAX_PROPERTY_VALUES: usize = 100;
pub const MAX_VALUE_CHARS: usize = 1024;

/// `protocol/standard-events.json`: the events the SDKs record themselves.
/// An application catalog cannot redeclare them.
pub const STANDARD_EVENTS_JSON: &str = include_str!("../../../protocol/standard-events.json");

/// A validated catalog. It serializes to the catalog JSON of docs/PROTOCOL.md;
/// deserializing checks the shape only, so use [`Catalog::parse`] for uploads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub version: u64,
    pub events: Vec<CatalogEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogEvent {
    pub name: String,
    pub description: String,
    pub properties: Vec<CatalogProperty>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogProperty {
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: PropertyType,
    /// The only strings a `string` property takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    /// A free-text `string`, which may carry personal data.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text: bool,
    pub required: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyType {
    String,
    Integer,
    Number,
    Boolean,
}

/// Why a catalog is refused; the codes of `protocol/fixtures/catalog.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogReason {
    UnsupportedVersion,
    InvalidName,
    DuplicateName,
    MissingDescription,
    InvalidDescription,
    InvalidType,
    UndeclaredText,
    InvalidValues,
    MalformedCatalog,
    StandardEvent,
}

impl CatalogReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedVersion => "unsupported_version",
            Self::InvalidName => "invalid_name",
            Self::DuplicateName => "duplicate_name",
            Self::MissingDescription => "missing_description",
            Self::InvalidDescription => "invalid_description",
            Self::InvalidType => "invalid_type",
            Self::UndeclaredText => "undeclared_text",
            Self::InvalidValues => "invalid_values",
            Self::MalformedCatalog => "malformed_catalog",
            Self::StandardEvent => "standard_event",
        }
    }
}

impl fmt::Display for CatalogReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A refused catalog. It displays as `<reason>: <detail>`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}: {detail}")]
pub struct CatalogError {
    pub reason: CatalogReason,
    pub detail: String,
}

impl CatalogError {
    fn new(reason: CatalogReason, detail: impl Into<String>) -> Self {
        Self {
            reason,
            detail: detail.into(),
        }
    }
}

// The upload shape: every field the format allows, with the value domains
// checked afterwards so that each refusal gets its own reason.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCatalog {
    #[serde(rename = "version")]
    _version: serde::de::IgnoredAny,
    events: Vec<RawEvent>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    name: String,
    description: String,
    properties: Vec<RawProperty>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProperty {
    name: String,
    description: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    values: Option<Vec<String>>,
    #[serde(default)]
    text: Option<bool>,
    required: bool,
}

impl Catalog {
    /// Validates an application catalog per docs/PROTOCOL.md, refusing the
    /// names of the standard events.
    pub fn parse(value: &Value) -> Result<Self, CatalogError> {
        parse(value, true)
    }

    /// Event names in declaration order.
    pub fn event_names(&self) -> impl Iterator<Item = &str> {
        self.events.iter().map(|event| event.name.as_str())
    }

    pub fn event(&self, name: &str) -> Option<&CatalogEvent> {
        self.events.iter().find(|event| event.name == name)
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("serializable catalog")
    }
}

/// The parsed `protocol/standard-events.json`.
pub fn standard_catalog() -> &'static Catalog {
    static STANDARD: OnceLock<Catalog> = OnceLock::new();
    STANDARD.get_or_init(|| {
        let value: Value =
            serde_json::from_str(STANDARD_EVENTS_JSON).expect("standard-events.json is JSON");
        parse(&value, false).expect("standard-events.json is a valid catalog")
    })
}

/// Whether the SDKs record `name` themselves.
pub fn is_standard_event(name: &str) -> bool {
    standard_catalog().event(name).is_some()
}

fn parse(value: &Value, refuse_standard: bool) -> Result<Catalog, CatalogError> {
    use CatalogReason::*;

    let root = value
        .as_object()
        .ok_or_else(|| CatalogError::new(MalformedCatalog, "the catalog is not a JSON object"))?;
    // A later version may change everything else, so it is read first.
    match root.get("version") {
        Some(Value::Number(number)) if number.as_u64() == Some(CATALOG_VERSION) => {}
        Some(Value::Number(number)) => {
            return Err(CatalogError::new(
                UnsupportedVersion,
                format!("version {number} is not {CATALOG_VERSION}"),
            ));
        }
        _ => {
            return Err(CatalogError::new(
                MalformedCatalog,
                "version is missing or not a number",
            ));
        }
    }
    let raw = RawCatalog::deserialize(value)
        .map_err(|error| CatalogError::new(MalformedCatalog, error.to_string()))?;
    if raw.events.len() > MAX_CATALOG_EVENTS {
        return Err(CatalogError::new(
            MalformedCatalog,
            format!("a catalog declares at most {MAX_CATALOG_EVENTS} events"),
        ));
    }

    let mut events = Vec::with_capacity(raw.events.len());
    let mut event_names = HashSet::with_capacity(raw.events.len());
    for event in raw.events {
        let name = event.name;
        if !snake_case(&name, MAX_EVENT_NAME_CHARS) {
            return Err(CatalogError::new(
                InvalidName,
                format!(
                    "event {name:?} is not snake case of 1 to {MAX_EVENT_NAME_CHARS} characters"
                ),
            ));
        }
        if refuse_standard && is_standard_event(&name) {
            return Err(CatalogError::new(
                StandardEvent,
                format!("event {name:?} is recorded by the SDKs themselves"),
            ));
        }
        if !event_names.insert(name.clone()) {
            return Err(CatalogError::new(
                DuplicateName,
                format!("event {name:?} is declared twice"),
            ));
        }
        description(&event.description, || format!("event {name:?}"))?;
        if event.properties.len() > MAX_CATALOG_PROPERTIES {
            return Err(CatalogError::new(
                MalformedCatalog,
                format!("event {name:?} declares more than {MAX_CATALOG_PROPERTIES} properties"),
            ));
        }

        let mut properties = Vec::with_capacity(event.properties.len());
        let mut property_names = HashSet::with_capacity(event.properties.len());
        for property in event.properties {
            let path = format!("{name}.{}", property.name);
            if !snake_case(&property.name, MAX_PROPERTY_NAME_CHARS) {
                return Err(CatalogError::new(
                    InvalidName,
                    format!(
                        "property {path:?} is not snake case of 1 to {MAX_PROPERTY_NAME_CHARS} characters"
                    ),
                ));
            }
            if !property_names.insert(property.name.clone()) {
                return Err(CatalogError::new(
                    DuplicateName,
                    format!("property {path:?} is declared twice"),
                ));
            }
            description(&property.description, || format!("property {path:?}"))?;
            let kind = match property.kind.as_str() {
                "string" => PropertyType::String,
                "integer" => PropertyType::Integer,
                "number" => PropertyType::Number,
                "boolean" => PropertyType::Boolean,
                other => {
                    return Err(CatalogError::new(
                        InvalidType,
                        format!(
                            "property {path:?} has type {other:?}, not string, integer, number or boolean"
                        ),
                    ));
                }
            };
            let text = match property.text {
                None => false,
                Some(true) => true,
                Some(false) => {
                    return Err(CatalogError::new(
                        MalformedCatalog,
                        format!("property {path:?} has text false; omit text instead"),
                    ));
                }
            };
            match (kind, &property.values, text) {
                (PropertyType::String, Some(_), true) => {
                    return Err(CatalogError::new(
                        InvalidValues,
                        format!("property {path:?} declares both values and text"),
                    ));
                }
                (PropertyType::String, None, false) => {
                    return Err(CatalogError::new(
                        UndeclaredText,
                        format!("string property {path:?} declares neither values nor text: true"),
                    ));
                }
                (PropertyType::String, Some(values), false) => check_values(values, &path)?,
                (PropertyType::String, None, true) => {}
                (_, None, false) => {}
                (_, _, _) => {
                    return Err(CatalogError::new(
                        InvalidValues,
                        format!("property {path:?} declares values or text but is not a string"),
                    ));
                }
            }
            properties.push(CatalogProperty {
                name: property.name,
                description: property.description,
                kind,
                values: property.values,
                text,
                required: property.required,
            });
        }
        events.push(CatalogEvent {
            name,
            description: event.description,
            properties,
        });
    }
    Ok(Catalog {
        version: CATALOG_VERSION,
        events,
    })
}

/// `^[a-z][a-z0-9_]*$` with at most `max` characters.
fn snake_case(name: &str, max: usize) -> bool {
    let mut bytes = name.bytes();
    name.len() <= max
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn description(text: &str, subject: impl Fn() -> String) -> Result<(), CatalogError> {
    if text.trim().is_empty() {
        return Err(CatalogError::new(
            CatalogReason::MissingDescription,
            format!("{} has no description", subject()),
        ));
    }
    if text.chars().count() > MAX_DESCRIPTION_CHARS || text.chars().any(off_the_line) {
        return Err(CatalogError::new(
            CatalogReason::InvalidDescription,
            format!(
                "the description of {} is not one line of at most {MAX_DESCRIPTION_CHARS} characters without control characters",
                subject()
            ),
        ));
    }
    Ok(())
}

/// A control character, line breaks included, or a Unicode line or paragraph separator.
fn off_the_line(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

fn check_values(values: &[String], path: &str) -> Result<(), CatalogError> {
    if values.is_empty() || values.len() > MAX_PROPERTY_VALUES {
        return Err(CatalogError::new(
            CatalogReason::InvalidValues,
            format!("property {path:?} declares 1 to {MAX_PROPERTY_VALUES} values"),
        ));
    }
    let mut seen = HashSet::with_capacity(values.len());
    for value in values {
        let chars = value.chars().count();
        if chars == 0 || chars > MAX_VALUE_CHARS || value.chars().any(char::is_control) {
            return Err(CatalogError::new(
                CatalogReason::InvalidValues,
                format!(
                    "a value of property {path:?} is not 1 to {MAX_VALUE_CHARS} characters without control characters"
                ),
            ));
        }
        if !seen.insert(value.as_str()) {
            return Err(CatalogError::new(
                CatalogReason::InvalidValues,
                format!("property {path:?} repeats the value {value:?}"),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../../protocol/fixtures/catalog.json")).unwrap()
    }

    fn reason(catalog: Value) -> CatalogReason {
        Catalog::parse(&catalog).unwrap_err().reason
    }

    fn with_property(property: Value) -> Value {
        json!({"version": 1, "events": [{"name": "a", "description": "One.", "properties": [property]}]})
    }

    #[test]
    fn every_invalid_fixture_is_refused_with_its_reason() {
        let fixture = fixture();
        let cases = fixture["invalid"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let error = Catalog::parse(&case["catalog"]).expect_err(name);
            assert_eq!(error.reason.as_str(), case["reason"], "{name}: {error}");
            assert!(
                error
                    .to_string()
                    .starts_with(&format!("{}: ", error.reason)),
                "{name}: {error}"
            );
        }
    }

    #[test]
    fn the_fixture_catalog_round_trips() {
        let fixture = fixture();
        let catalog = Catalog::parse(&fixture["catalog"]).unwrap();
        assert_eq!(catalog.to_value(), fixture["catalog"]);
        assert_eq!(
            catalog.event_names().collect::<Vec<_>>(),
            ["export_completed", "project_created"]
        );
        let title = &catalog.event("export_completed").unwrap().properties[5];
        assert_eq!(
            (title.kind, title.text, title.required),
            (PropertyType::String, true, false)
        );
        let stored: Catalog = serde_json::from_value(fixture["catalog"].clone()).unwrap();
        assert_eq!(stored, catalog);
    }

    #[test]
    fn the_standard_events_are_a_valid_catalog() {
        let standard = standard_catalog();
        let value: Value = serde_json::from_str(STANDARD_EVENTS_JSON).unwrap();
        assert_eq!(standard.to_value(), value);
        assert_eq!(
            standard.event_names().collect::<Vec<_>>(),
            [
                "app_installed",
                "app_updated",
                "app_opened",
                "app_backgrounded",
                "page_view"
            ]
        );
        for name in standard.event_names() {
            assert!(is_standard_event(name));
            let redeclared = json!({"version": 1, "events": [{"name": name, "description": "Mine.", "properties": []}]});
            assert_eq!(reason(redeclared), CatalogReason::StandardEvent, "{name}");
        }
        assert!(!is_standard_event("export_completed"));
    }

    #[test]
    fn names_are_snake_case_within_their_limits() {
        let event = |name: &str| json!({"version": 1, "events": [{"name": name, "description": "One.", "properties": []}]});
        assert!(Catalog::parse(&event(&format!("a{}", "_9".repeat(99)))).is_ok());
        assert!(Catalog::parse(&event(&"a".repeat(200))).is_ok());
        for name in ["", "9a", "_a", "a-b", "aB", "é", &"a".repeat(201)] {
            assert_eq!(reason(event(name)), CatalogReason::InvalidName, "{name:?}");
        }
        let property = |name: &str| {
            with_property(
                json!({"name": name, "description": "B.", "type": "boolean", "required": true}),
            )
        };
        assert!(Catalog::parse(&property(&"b".repeat(128))).is_ok());
        assert_eq!(
            reason(property(&"b".repeat(129))),
            CatalogReason::InvalidName
        );
        assert_eq!(reason(property("B")), CatalogReason::InvalidName);
    }

    #[test]
    fn descriptions_are_one_line_within_the_limit() {
        let event = |description: &str| json!({"version": 1, "events": [{"name": "a", "description": description, "properties": []}]});
        assert!(Catalog::parse(&event(&"é".repeat(1000))).is_ok());
        assert_eq!(
            reason(event(&"x".repeat(1001))),
            CatalogReason::InvalidDescription
        );
        // PostgreSQL cannot store U+0000; other control characters do not belong either.
        for text in [
            "One\rTwo",
            "One\u{2028}Two",
            "One\u{0}Two",
            "One\tTwo",
            "One\u{7F}",
        ] {
            assert_eq!(reason(event(text)), CatalogReason::InvalidDescription);
        }
        assert_eq!(reason(event("\t\n")), CatalogReason::MissingDescription);
    }

    #[test]
    fn values_are_distinct_bounded_strings() {
        let values = |values: Value| {
            with_property(
                json!({"name": "b", "description": "B.", "type": "string", "values": values, "required": true}),
            )
        };
        let many: Vec<String> = (0..100).map(|i| format!("v{i}")).collect();
        assert!(Catalog::parse(&values(json!(many))).is_ok());
        let too_many: Vec<String> = (0..101).map(|i| format!("v{i}")).collect();
        for refused in [
            json!([]),
            json!(too_many),
            json!([""]),
            json!(["x".repeat(1025)]),
            json!(["x\u{0}"]),
            json!(["x\ny"]),
        ] {
            assert_eq!(reason(values(refused)), CatalogReason::InvalidValues);
        }
        assert!(Catalog::parse(&values(json!(["x".repeat(1024)]))).is_ok());
        let text_on_number = with_property(
            json!({"name": "b", "description": "B.", "type": "number", "text": true, "required": true}),
        );
        assert_eq!(reason(text_on_number), CatalogReason::InvalidValues);
    }

    #[test]
    fn structure_errors_are_malformed() {
        let cases = [
            json!([]),
            json!({"events": []}),
            json!({"version": "1", "events": []}),
            json!({"version": 1}),
            json!({"version": 1, "events": [], "source": "desktop"}),
            json!({"version": 1, "events": [{"name": "a", "properties": []}]}),
            json!({"version": 1, "events": [{"name": "a", "description": "One."}]}),
            with_property(
                json!({"name": "b", "description": "B.", "type": "boolean", "required": "yes"}),
            ),
            with_property(
                json!({"name": "b", "description": "B.", "type": "boolean", "required": true, "pii": false}),
            ),
            with_property(
                json!({"name": "b", "description": "B.", "type": "string", "text": false, "required": true}),
            ),
        ];
        for case in cases {
            assert_eq!(
                reason(case.clone()),
                CatalogReason::MalformedCatalog,
                "{case}"
            );
        }
        assert_eq!(
            reason(json!({"version": 3, "events": "later"})),
            CatalogReason::UnsupportedVersion
        );
    }

    #[test]
    fn limits_on_events_and_properties() {
        let events: Vec<Value> = (0..1001)
            .map(|i| json!({"name": format!("e{i}"), "description": "E.", "properties": []}))
            .collect();
        let catalog = |events: &[Value]| json!({"version": 1, "events": events});
        assert!(Catalog::parse(&catalog(&events[..1000])).is_ok());
        assert_eq!(reason(catalog(&events)), CatalogReason::MalformedCatalog);
        let properties: Vec<Value> = (0..129)
            .map(|i| json!({"name": format!("p{i}"), "description": "P.", "type": "integer", "required": false}))
            .collect();
        let event = |properties: &[Value]| json!({"version": 1, "events": [{"name": "a", "description": "A.", "properties": properties}]});
        assert!(Catalog::parse(&event(&properties[..128])).is_ok());
        assert_eq!(reason(event(&properties)), CatalogReason::MalformedCatalog);
    }
}
