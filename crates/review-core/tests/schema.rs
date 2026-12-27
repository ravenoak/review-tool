//! The JSON Schema of the model (ADR 0028, R93): the contract that
//! `review-tool schema` prints. These tests read the schema as JSON and check
//! the settings and the six attributes that shape it. That every fixture model
//! validates against it is Task 46.

use review_core::model::SCHEMA_VERSION;
use review_core::model_schema;
use serde_json::Value;

fn schema() -> Value {
    serde_json::from_str(&model_schema()).expect("the schema is valid JSON")
}

/// Calls `f` on `value` and on every value inside it.
fn walk(value: &Value, f: &mut dyn FnMut(&Value)) {
    f(value);
    match value {
        Value::Array(items) => items.iter().for_each(|v| walk(v, f)),
        Value::Object(map) => map.values().for_each(|v| walk(v, f)),
        _ => {}
    }
}

/// Every object key in the schema, at any depth.
fn all_keys(value: &Value) -> Vec<String> {
    let mut keys = Vec::new();
    walk(value, &mut |v| {
        if let Value::Object(map) = v {
            keys.extend(map.keys().cloned());
        }
    });
    keys
}

#[test]
fn the_schema_is_draft_2020_12_with_one_trailing_newline() {
    let text = model_schema();
    assert!(
        text.ends_with("}\n"),
        "{:?}",
        &text[text.len().saturating_sub(20)..]
    );
    assert!(!text.ends_with("\n\n"));
    let schema = schema();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(schema["title"], "Model");
    // Two-space indent, the way the model JSON is printed.
    assert!(text.starts_with("{\n  \""), "{text}");
}

#[test]
fn the_schema_is_the_same_bytes_every_time() {
    let first = model_schema();
    assert!(!first.is_empty());
    assert_eq!(first, model_schema());
}

#[test]
fn schema_version_is_one_and_the_schema_pins_it_with_a_const() {
    // The freeze (ADR 0012): the version is 1 from M1.7.
    assert_eq!(SCHEMA_VERSION, 1);
    let schema = schema();
    let version = &schema["properties"]["schema_version"];
    assert_eq!(version["const"], SCHEMA_VERSION, "{version}");
    assert_eq!(version["type"], "integer");
    assert!(
        schema["required"]
            .as_array()
            .expect("required")
            .contains(&Value::from("schema_version"))
    );
}

/// The guard for `for_serialize()`. `schema_for!` describes what a type reads,
/// and an `Option` field that the type always writes is then not required. The
/// schema must describe what is written: these ten names are always present.
#[test]
fn always_written_option_fields_are_required() {
    let schema = schema();
    let required = |def: &str| -> Vec<String> {
        schema["$defs"][def]["required"]
            .as_array()
            .unwrap_or_else(|| panic!("no required list on {def}"))
            .iter()
            .map(|v| v.as_str().expect("a name").to_owned())
            .collect()
    };
    let file = required("ModelFile");
    for name in [
        "old_path",
        "new_path",
        "old_path_bytes_hex",
        "new_path_bytes_hex",
        "old_mode",
        "new_mode",
        "old_oid",
        "new_oid",
        "similarity_percent",
    ] {
        assert!(
            file.iter().any(|n| n == name),
            "ModelFile lacks {name}: {file:?}"
        );
    }
    assert!(required("Config").iter().any(|n| n == "oid"));
}

#[test]
fn the_schema_has_no_format_key() {
    // `RestrictFormats` drops the non-standard `uint`, `uint16` and `uint32`.
    let keys = all_keys(&schema());
    assert!(!keys.iter().any(|k| k == "format"), "a format key is left");
}

/// The printed schema stays open (ADR 0012: after the freeze the schema only
/// grows by adding fields, so a saved copy must accept a later model of the
/// same version). Only the test copy is closed.
#[test]
fn the_printed_schema_is_open() {
    let keys = all_keys(&schema());
    assert!(
        !keys.iter().any(|k| k == "additionalProperties"),
        "the printed schema closes an object"
    );
}

/// The five fields that `serde` leaves out when `None`: the schema must not
/// allow `null` for them, because the engine never writes one.
#[test]
fn a_field_skipped_when_none_does_not_allow_null() {
    let schema = schema();
    for (def, field) in [
        ("Config", "reason"),
        ("Config", "error"),
        ("ModelFile", "test_links"),
        ("ModelHunk", "confidence_milli"),
        ("Edge", "scope"),
    ] {
        let property = &schema["$defs"][def]["properties"][field];
        assert!(property.is_object(), "{def}.{field} is missing: {property}");
        let required = schema["$defs"][def]["required"]
            .as_array()
            .expect("required");
        assert!(
            !required.contains(&Value::from(field)),
            "{def}.{field} is required"
        );
        let mut allows_null = false;
        walk(property, &mut |v| {
            if let Value::Object(map) = v {
                allows_null |= map.get("type") == Some(&Value::from("null"))
                    || map
                        .get("type")
                        .and_then(Value::as_array)
                        .is_some_and(|t| t.contains(&Value::from("null")))
                    || map.get("const") == Some(&Value::Null)
                    || map.contains_key("anyOf");
            }
        });
        assert!(!allows_null, "{def}.{field} allows null: {property}");
    }
}

/// Fields that are always written but may be `null` stay nullable.
#[test]
fn a_field_that_is_written_as_null_allows_null() {
    let schema = schema();
    let old_path = &schema["$defs"]["ModelFile"]["properties"]["old_path"];
    assert!(old_path.to_string().contains("null"), "{old_path}");
}
