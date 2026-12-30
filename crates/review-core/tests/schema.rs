//! The JSON Schema of the model (ADR 0028, R93): the contract that
//! `review-tool schema` prints. These tests read the schema as JSON and check
//! the settings and the six attributes that shape it. The conformance tests at
//! the end (Task 46) run the test-only validator, `review_testkit::schema_check`,
//! over the model of every fixture. They live here, and not in `review-cli`,
//! because `build_model` and `Model::to_json` are reachable in process: no
//! `rvt` run, no process per fixture. The variant tests (every enum value and the
//! structs no fixture emits) are unit tests in `src/schema.rs`, because
//! `SymKind` and `Language` cannot be named from outside the crate.

use review_core::model::SCHEMA_VERSION;
use review_core::{Options, build_model, model_schema};
use review_testkit::schema_check::{close, validate};
use review_testkit::{Scenario, openable_scenarios, uses};
use serde_json::{Value, json};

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
fn schema_version_is_two_and_the_schema_pins_it_with_a_const() {
    // M3.1 bumped it from the frozen 1: 2 is unstable until the M3.5 freeze.
    assert_eq!(SCHEMA_VERSION, 2);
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

/// The general rule behind the test below: a property that is not in `required`
/// is one that serde leaves out when it has no value, so it must not allow
/// `null` or an `anyOf` (the shape `Option<T>` gets without the attribute).
/// A sixth such field without its attribute fails here, with no list to update.
#[test]
fn no_optional_property_allows_null() {
    let schema = schema();
    let mut checked = 0;
    let mut roots: Vec<(&str, &Value)> = vec![("root", &schema)];
    let defs = schema["$defs"].as_object().expect("$defs");
    roots.extend(defs.iter().map(|(k, v)| (k.as_str(), v)));
    for (name, def) in roots {
        let Some(properties) = def["properties"].as_object() else {
            continue;
        };
        let required: Vec<&str> = def["required"]
            .as_array()
            .map(|r| r.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        for (field, property) in properties {
            if required.contains(&field.as_str()) {
                continue;
            }
            checked += 1;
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
            assert!(
                !allows_null,
                "{name}.{field} is optional and allows null: {property}"
            );
        }
    }
    assert!(checked >= 5, "only {checked} optional properties were seen");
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

// ---- conformance (Task 46) ----

/// The printed schema with every object closed (`additionalProperties: false`).
fn closed_schema() -> Value {
    let mut schema = schema();
    close(&mut schema);
    schema
}

fn model_json(s: &Scenario) -> Option<Value> {
    let model = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default()).ok()?;
    Some(serde_json::from_str(&model.to_json()).expect("the model JSON parses"))
}

/// The models of every fixture that has one. `unrelated` has no merge base, so
/// `rvt model` exits 2 on it and it has no model. The other 68 exit 0.
#[test]
fn every_fixture_model_validates_against_the_closed_schema() {
    let schema = closed_schema();
    let (mut checked, mut without) = (0_usize, Vec::new());
    for (name, scenario) in openable_scenarios() {
        match model_json(&scenario) {
            Some(model) => {
                validate(&schema, &model).unwrap_or_else(|e| panic!("fixture {name}: {e}"));
                checked += 1;
            }
            None => without.push(name),
        }
    }
    // A registry change must not shrink the check unseen: 68 today.
    assert!(checked >= 60, "only {checked} fixture models were checked");
    assert_eq!(without, ["unrelated"], "only `unrelated` has no model");
}

/// M3.2: the closed schema allows the `clause_matches` edge and the `modified`
/// clause nodes of a real model, and refuses a `matched` field with a value or a
/// key it does not list.
#[test]
fn the_closed_schema_covers_the_clause_matches_edge() {
    let schema = closed_schema();
    let model = model_json(&review_testkit::clause_matches()).expect("a model");
    validate(&schema, &model).expect("the model of clause_matches is valid");
    let edge = model["edges"]
        .as_array()
        .expect("edges")
        .iter()
        .position(|e| e["kind"] == "clause_matches")
        .expect("a clause_matches edge");
    assert!(model["edges"][edge]["matched"].is_object());
    for (what, pointer, value, names) in [
        (
            "unknown via",
            format!("/edges/{edge}/matched/via"),
            json!("sentence"),
            format!("$.edges[{edge}].matched.via"),
        ),
        (
            "unknown relation",
            format!("/edges/{edge}/matched/relation"),
            json!("split"),
            format!("$.edges[{edge}].matched.relation"),
        ),
        (
            "a score that is not a number",
            format!("/edges/{edge}/matched/similarity_milli"),
            json!("high"),
            format!("$.edges[{edge}].matched.similarity_milli"),
        ),
        (
            "text_equal is not a boolean",
            format!("/edges/{edge}/matched/text_equal"),
            json!("yes"),
            format!("$.edges[{edge}].matched.text_equal"),
        ),
        (
            "an unknown key",
            format!("/edges/{edge}/matched/verdict"),
            json!("same"),
            format!("$.edges[{edge}].matched"),
        ),
    ] {
        let mut bad = model.clone();
        match what {
            "an unknown key" => {
                bad["edges"][edge]["matched"]["verdict"] = value;
            }
            _ => *bad.pointer_mut(&pointer).expect("a value") = value,
        }
        let err = validate(&schema, &bad).expect_err(what);
        assert!(err.contains(&names), "{what}: {err}");
    }
    // A key the match lacks.
    let mut bad = model.clone();
    bad["edges"][edge]["matched"]
        .as_object_mut()
        .expect("an object")
        .remove("ambiguous");
    assert!(validate(&schema, &bad).is_err());
    // `modified` is a state the schema already lists, and a clause node of that
    // state is valid.
    assert!(
        model["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .any(|n| n["kind"] == "clause" && n["state"] == "modified")
    );
}

fn uses_model() -> Value {
    let model = model_json(&uses()).expect("the `uses` fixture has a model");
    assert!(!model["edges"].as_array().expect("edges").is_empty());
    assert!(!model["nodes"].as_array().expect("nodes").is_empty());
    assert!(!model["hunks"].as_array().expect("hunks").is_empty());
    model
}

/// M3.1: the closed schema allows the clause node and the `in_clause` edge that a
/// real model holds, and refuses a clause node with a value it does not list.
#[test]
fn the_closed_schema_covers_the_clause_node_and_the_in_clause_edge() {
    let schema = closed_schema();
    let model = model_json(&review_testkit::governance_clauses()).expect("a model");
    validate(&schema, &model).expect("the model of governance_clauses is valid");
    let nodes = model["nodes"].as_array().expect("nodes");
    let at = nodes
        .iter()
        .position(|n| n["kind"] == "clause")
        .expect("a clause node");
    let edge = model["edges"]
        .as_array()
        .expect("edges")
        .iter()
        .position(|e| e["kind"] == "in_clause")
        .expect("an in_clause edge");
    for (what, pointer, value, names) in [
        (
            "unknown block kind",
            format!("/nodes/{at}/block_kind"),
            json!("section"),
            format!("$.nodes[{at}].block_kind"),
        ),
        (
            "unknown container",
            format!("/nodes/{at}/containers"),
            json!(["table"]),
            format!("$.nodes[{at}].containers[0]"),
        ),
        (
            "heading_path is not a list",
            format!("/nodes/{at}/heading_path"),
            json!("Title"),
            format!("$.nodes[{at}].heading_path"),
        ),
        (
            "span has no side",
            format!("/nodes/{at}/span/side"),
            json!("both"),
            format!("$.nodes[{at}].span.side"),
        ),
        (
            "byte_len is negative",
            format!("/nodes/{at}/byte_len"),
            json!(-1),
            format!("$.nodes[{at}].byte_len"),
        ),
        (
            "unknown edge kind",
            format!("/edges/{edge}/kind"),
            json!("in_section"),
            format!("$.edges[{edge}].kind"),
        ),
    ] {
        let mut bad = model.clone();
        *bad.pointer_mut(&pointer).expect("a value") = value;
        let err = validate(&schema, &bad).expect_err(what);
        assert!(err.contains(&names), "{what}: {err}");
    }
    // The clause fields are in the schema of `Node`, so they are allowed there.
    let props = &schema["$defs"]["Node"]["properties"];
    for field in [
        "side",
        "block_kind",
        "containers",
        "heading_path",
        "heading_path_hex",
        "heading_cut",
        "text_digest",
        "span",
        "byte_start",
        "byte_len",
    ] {
        assert!(props.get(field).is_some(), "Node lacks {field}");
    }
    // `heading_cut` is never written as `null`.
    assert!(
        !props["heading_cut"].to_string().contains("null"),
        "{}",
        props["heading_cut"]
    );
}

#[test]
fn the_printed_schema_validates_a_model_with_an_extra_field_but_the_closed_copy_does_not() {
    let mut model = uses_model();
    validate(&closed_schema(), &model).expect("the unchanged model is valid");
    model["extra_field"] = json!(1);
    validate(&schema(), &model).expect("the open schema allows an extra field");
    let err = validate(&closed_schema(), &model).expect_err("the closed copy rejects it");
    assert!(err.contains("$.extra_field"), "{err}");
}

enum Edit {
    Set(&'static str, Value),
    Remove(&'static str),
}

fn apply(model: &mut Value, edit: &Edit) {
    match edit {
        Edit::Set(pointer, value) => match model.pointer_mut(pointer) {
            Some(slot) => *slot = value.clone(),
            None => {
                // A key the engine leaves out: add it.
                let (parent, key) = pointer.rsplit_once('/').expect("a pointer");
                model.pointer_mut(parent).expect("a parent")[key] = value.clone();
            }
        },
        Edit::Remove(pointer) => {
            let (parent, key) = pointer.rsplit_once('/').expect("a pointer");
            let parent = model.pointer_mut(parent).expect("a parent");
            let removed = match parent {
                Value::Object(map) => map.remove(key).is_some(),
                _ => false,
            };
            assert!(removed, "{pointer} is not in the model");
        }
    }
}

/// The 13 corruptions of the M1.7 spike, each on a real model, and the path the
/// message must name.
#[test]
fn every_corruption_of_a_real_model_is_rejected_and_named() {
    let corruptions: [(&str, Edit, &str); 13] = [
        ("missing revisions", Edit::Remove("/revisions"), "revisions"),
        (
            "missing edge provenance",
            Edit::Remove("/edges/0/provenance"),
            "$.edges[0]",
        ),
        (
            "old_start is a string",
            Edit::Set("/hunks/0/old_start", json!("3")),
            "$.hunks[0].old_start",
        ),
        (
            "new_len is negative",
            Edit::Set("/hunks/0/new_len", json!(-1)),
            "$.hunks[0].new_len",
        ),
        (
            "unknown tier",
            Edit::Set("/hunks/0/tier", json!("t9")),
            "$.hunks[0].tier",
        ),
        (
            "unknown edge kind",
            Edit::Set("/edges/0/kind", json!("calls")),
            "$.edges[0].kind",
        ),
        (
            "unknown flag",
            Edit::Set("/hunks/0/flags", json!(["shiny"])),
            "$.hunks[0].flags[0]",
        ),
        (
            "revisions.base is null",
            Edit::Set("/revisions/base", Value::Null),
            "$.revisions.base",
        ),
        (
            "config.error is null",
            Edit::Set("/config/error", Value::Null),
            "$.config.error",
        ),
        (
            "schema_version is 0",
            Edit::Set("/schema_version", json!(0)),
            "$.schema_version",
        ),
        (
            "extra field on a hunk",
            Edit::Set("/hunks/0/surprise", json!(true)),
            "$.hunks[0].surprise",
        ),
        (
            "extra field on the root",
            Edit::Set("/surprise", json!(true)),
            "$.surprise",
        ),
        (
            "extra field on a node",
            Edit::Set("/nodes/0/surprise", json!(true)),
            "$.nodes[0].surprise",
        ),
    ];
    let schema = closed_schema();
    let model = uses_model();
    validate(&schema, &model).expect("the model is valid before any corruption");
    for (name, edit, path) in &corruptions {
        let mut bad = model.clone();
        apply(&mut bad, edit);
        let err = validate(&schema, &bad)
            .expect_err(&format!("{name}: a corrupted model must be rejected"));
        assert!(
            err.contains(path),
            "{name}: the message lacks {path}: {err}"
        );
    }
}
