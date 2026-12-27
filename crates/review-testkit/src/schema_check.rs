//! A small JSON Schema validator for the tests (ADR 0028). RED stub: it fails
//! closed, so every check says "invalid" until the real one lands.

use serde_json::Value;

/// Checks `instance` against `schema`.
pub fn validate(_schema: &Value, _instance: &Value) -> Result<(), String> {
    Err("schema_check::validate is not implemented".to_owned())
}

/// Sets `additionalProperties: false` on every object schema that has `properties`.
pub fn close(_schema: &mut Value) {}
