//! Tests for the test-only schema validator (ADR 0028, Task 46). Each rejection
//! has its own test, and each message must name the path of the bad value.

use review_testkit::schema_check::{close, validate};
use serde_json::{Value, json};

/// A schema that uses every keyword the validator knows, in the shapes the
/// model's schema uses them.
fn schema() -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Thing",
        "description": "an annotation",
        "type": "object",
        "required": ["version", "name", "kind", "count", "tags", "nested", "choice", "both", "maybe"],
        "properties": {
            "version": {"type": "integer", "const": 1},
            "name": {"type": "string"},
            "kind": {"$ref": "#/$defs/Kind", "description": "a sibling of a $ref"},
            "count": {"type": "integer", "minimum": 0, "maximum": 10},
            "tags": {"type": "array", "items": {"type": "string"}},
            "nested": {
                "type": "object",
                "required": ["x"],
                "properties": {"x": {"type": "integer"}}
            },
            "choice": {"oneOf": [{"type": "string"}, {"type": "integer"}]},
            "both": {"oneOf": [{"type": "integer"}, {"minimum": 0}]},
            "maybe": {"type": ["string", "null"]},
            "properties": {"type": "string"}
        },
        "$defs": {"Kind": {"enum": ["a", "b"]}}
    })
}

/// `both` holds a string: the first branch (an integer) does not match, and the
/// second (`minimum` with no `type`) ignores a string, so exactly one matches.
fn valid() -> Value {
    json!({
        "version": 1,
        "name": "pantry",
        "kind": "a",
        "count": 3,
        "tags": ["x", "y"],
        "nested": {"x": 1},
        "choice": "text",
        "both": "text",
        "maybe": null
    })
}

/// Asserts the instance is invalid and the message holds `path` and `why`.
fn rejects(instance: &Value, path: &str, why: &str) {
    let err = validate(&schema(), instance).expect_err("should be invalid");
    assert!(err.contains(path), "message lacks {path:?}: {err}");
    assert!(err.contains(why), "message lacks {why:?}: {err}");
}

fn with(field: &str, value: Value) -> Value {
    let mut v = valid();
    v[field] = value;
    v
}

#[test]
fn it_accepts_a_valid_instance() {
    validate(&schema(), &valid()).expect("valid");
}

#[test]
fn it_accepts_the_other_side_of_each_alternative() {
    // An integer, a string, null and a string for `maybe`; an integer for `choice`.
    validate(&schema(), &with("choice", json!(7))).expect("choice as integer");
    validate(&schema(), &with("maybe", json!("text"))).expect("maybe as string");
}

#[test]
fn a_missing_required_field_is_named() {
    let mut v = valid();
    v.as_object_mut().expect("object").remove("name");
    rejects(&v, "$", "missing required field \"name\"");
}

#[test]
fn a_missing_required_field_in_a_nested_object_names_the_path() {
    rejects(&with("nested", json!({})), "$.nested", "\"x\"");
}

#[test]
fn a_wrong_type_is_rejected() {
    rejects(&with("name", json!(5)), "$.name", "string");
}

#[test]
fn an_unknown_enum_value_is_rejected() {
    rejects(&with("kind", json!("c")), "$.kind", "\"c\"");
}

#[test]
fn a_wrong_const_is_rejected() {
    rejects(&with("version", json!(0)), "$.version", "1 was expected");
}

#[test]
fn an_extra_field_passes_the_open_schema_and_fails_the_closed_copy() {
    let extra = with("surprise", json!(true));
    validate(&schema(), &extra).expect("the open schema allows it");
    let mut closed = schema();
    close(&mut closed);
    let err = validate(&closed, &extra).expect_err("the closed copy rejects it");
    assert!(err.contains("$.surprise"), "{err}");
    validate(&closed, &valid()).expect("the closed copy keeps a valid instance valid");
    let nested = with("nested", json!({"x": 1, "y": 2}));
    let err = validate(&closed, &nested).expect_err("closed at depth");
    assert!(err.contains("$.nested.y"), "{err}");
}

#[test]
fn a_number_above_the_maximum_is_rejected() {
    rejects(&with("count", json!(11)), "$.count", "maximum");
}

#[test]
fn a_number_below_the_minimum_is_rejected() {
    rejects(&with("count", json!(-1)), "$.count", "minimum");
}

#[test]
fn a_non_integer_where_an_integer_is_required_is_rejected() {
    rejects(&with("count", json!(1.5)), "$.count", "integer");
}

#[test]
fn an_array_where_an_object_is_expected_is_rejected() {
    rejects(&with("nested", json!([])), "$.nested", "object");
}

#[test]
fn a_string_where_an_array_is_expected_is_rejected() {
    rejects(&with("tags", json!("x")), "$.tags", "array");
}

#[test]
fn an_item_of_the_wrong_type_in_an_array_is_rejected() {
    rejects(&with("tags", json!(["a", 1])), "$.tags[1]", "string");
}

#[test]
fn a_one_of_that_matches_none_is_rejected() {
    rejects(&with("choice", json!(true)), "$.choice", "none");
}

#[test]
fn a_one_of_that_matches_two_is_rejected() {
    // 5 is an integer and is at least 0: both branches match.
    rejects(&with("both", json!(5)), "$.both", "2 alternatives");
}

#[test]
fn a_null_where_a_string_is_required_is_rejected() {
    rejects(&with("name", Value::Null), "$.name", "null");
}

#[test]
fn a_type_list_without_null_rejects_null_and_one_with_null_accepts_it() {
    validate(&schema(), &with("maybe", Value::Null)).expect("null allowed by the list");
    rejects(&with("maybe", json!(1)), "$.maybe", "type");
}

// ---- the schema itself is checked, and fails closed ----

fn with_keyword(keyword: &str, value: Value) -> Value {
    let mut s = schema();
    s["properties"]["name"][keyword] = value;
    s
}

#[test]
fn an_unknown_keyword_is_an_error_not_a_skip() {
    for (keyword, value) in [
        ("pattern", json!("^a")),
        ("format", json!("uint")),
        ("anyOf", json!([])),
        ("allOf", json!([])),
        ("default", json!("x")),
        ("minLength", json!(1)),
    ] {
        let err = validate(&with_keyword(keyword, value), &valid())
            .expect_err(&format!("{keyword} must be an error"));
        assert!(err.contains(keyword), "{keyword}: {err}");
        assert!(err.contains("keyword"), "{keyword}: {err}");
    }
}

#[test]
fn an_unknown_keyword_in_a_branch_that_is_never_reached_is_still_an_error() {
    // In an unused `$defs` entry, and in a `oneOf` branch another branch beats.
    let mut s = schema();
    s["$defs"]["Unused"] = json!({"type": "string", "pattern": "x"});
    let err = validate(&s, &valid()).expect_err("unknown keyword in $defs");
    assert!(err.contains("pattern"), "{err}");
    let mut s = schema();
    s["properties"]["choice"]["oneOf"][1] = json!({"type": "integer", "format": "uint"});
    let err = validate(&s, &with("choice", json!("text"))).expect_err("in a oneOf branch");
    assert!(err.contains("format"), "{err}");
}

#[test]
fn the_annotation_keywords_are_not_errors() {
    // `$schema`, `title`, `description` and `$defs` are in `schema()`, and it validates.
    validate(&schema(), &valid()).expect("annotations are allowed");
}

#[test]
fn an_additional_properties_other_than_false_is_an_error() {
    let mut s = schema();
    s["additionalProperties"] = json!(true);
    let err = validate(&s, &valid()).expect_err("only false is supported");
    assert!(err.contains("additionalProperties"), "{err}");
}

#[test]
fn an_unresolved_ref_is_an_error() {
    let mut s = schema();
    s["properties"]["kind"]["$ref"] = json!("#/$defs/Nope");
    let err = validate(&s, &valid()).expect_err("unresolved");
    assert!(err.contains("#/$defs/Nope"), "{err}");
}

#[test]
fn a_non_local_ref_is_an_error() {
    for target in [
        "https://example.invalid/kind.json",
        "kind.json#/$defs/Kind",
        "other.json",
    ] {
        let mut s = schema();
        s["properties"]["kind"]["$ref"] = json!(target);
        let err = validate(&s, &valid()).expect_err("non-local");
        assert!(err.contains(target), "{target}: {err}");
    }
}

#[test]
fn an_unresolved_ref_in_a_branch_that_is_never_reached_is_still_an_error() {
    let mut s = schema();
    s["$defs"]["Unused"] = json!({"$ref": "#/$defs/Missing"});
    let err = validate(&s, &valid()).expect_err("unresolved");
    assert!(err.contains("#/$defs/Missing"), "{err}");
}

// ---- hostile schema and instance ----

#[test]
fn a_ref_cycle_stops_at_the_depth_limit() {
    // A refers to itself with no instance step in between: it would never end.
    let schema = json!({"$ref": "#/$defs/A", "$defs": {"A": {"$ref": "#/$defs/B"}, "B": {"$ref": "#/$defs/A"}}});
    let err = validate(&schema, &json!(1)).expect_err("a cycle");
    assert!(err.contains("deeper"), "{err}");
}

#[test]
fn a_schema_nested_deeper_than_the_limit_is_an_error_even_where_no_value_goes() {
    // The walk of the schema itself has a depth limit: 100 levels of `items`.
    let mut schema = json!({"type": "null"});
    for _ in 0..100 {
        schema = json!({"type": "array", "items": schema});
    }
    let err = validate(&schema, &json!(null)).expect_err("a deep schema");
    assert!(err.contains("nested deeper than"), "{err}");
}

#[test]
fn a_ref_that_points_at_itself_stops_at_the_depth_limit() {
    let schema = json!({"$ref": "#"});
    let err = validate(&schema, &json!(1)).expect_err("a cycle");
    assert!(err.contains("deeper"), "{err}");
}

/// Takes a nested array apart one level at a time, so that dropping it does
/// not recurse as deep as it is.
fn unnest(mut v: Value) {
    while let Value::Array(mut items) = v {
        v = items.pop().unwrap_or(Value::Null);
    }
}

#[test]
fn a_deep_instance_is_an_error_and_not_a_stack_overflow() {
    // A schema for any depth of nested arrays, and an instance 10,000 deep, on
    // a thread with 2 MiB of stack.
    let handle = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let schema = json!({
                "$ref": "#/$defs/A",
                "$defs": {"A": {"type": "array", "items": {"$ref": "#/$defs/A"}}}
            });
            let mut deep = json!([]);
            for _ in 0..10_000 {
                deep = Value::Array(vec![deep]);
            }
            let result = validate(&schema, &deep);
            unnest(deep);
            result
        })
        .expect("spawn");
    let err = handle
        .join()
        .expect("no stack overflow")
        .expect_err("too deep");
    assert!(err.contains("deeper"), "{err}");
}

#[test]
fn a_shallow_nesting_is_not_refused() {
    let schema = json!({
        "$ref": "#/$defs/A",
        "$defs": {"A": {"type": "array", "items": {"$ref": "#/$defs/A"}}}
    });
    let mut v = json!([]);
    for _ in 0..10 {
        v = Value::Array(vec![v]);
    }
    validate(&schema, &v).expect("10 levels is fine");
}

// ---- `close` ----

#[test]
fn close_sets_additional_properties_only_on_objects_with_properties() {
    let mut s = schema();
    close(&mut s);
    assert_eq!(s["additionalProperties"], json!(false));
    assert_eq!(
        s["properties"]["nested"]["additionalProperties"],
        json!(false)
    );
    // Not on a `$defs` container, an enum, a `oneOf` branch or an `items` schema
    // that has no `properties`.
    assert!(s["$defs"].get("additionalProperties").is_none());
    assert!(s["$defs"]["Kind"].get("additionalProperties").is_none());
    assert!(
        s["properties"]["choice"]["oneOf"][0]
            .get("additionalProperties")
            .is_none()
    );
    assert!(
        s["properties"]["choice"]
            .get("additionalProperties")
            .is_none()
    );
    assert!(
        s["properties"]["tags"]["items"]
            .get("additionalProperties")
            .is_none()
    );
}

#[test]
fn close_treats_a_field_called_properties_as_a_field() {
    // `schema()` has a property named "properties". The `properties` map of the
    // root must not itself be closed, which would add a field called
    // `additionalProperties` to it.
    let mut s = schema();
    close(&mut s);
    let keys: Vec<&String> = s["properties"].as_object().expect("map").keys().collect();
    assert!(
        !keys.iter().any(|k| *k == "additionalProperties"),
        "{keys:?}"
    );
    assert_eq!(s["properties"]["properties"], json!({"type": "string"}));
}

#[test]
fn close_reaches_object_schemas_in_defs_items_and_one_of() {
    let mut s = json!({
        "$defs": {"D": {"properties": {"a": {"type": "string"}}}},
        "type": "array",
        "items": {"properties": {"b": {"type": "string"}}},
    });
    s["oneOf"] = json!([{"type": "string"}, {"properties": {"c": {"type": "string"}}}]);
    close(&mut s);
    assert_eq!(s["$defs"]["D"]["additionalProperties"], json!(false));
    assert_eq!(s["items"]["additionalProperties"], json!(false));
    assert_eq!(s["oneOf"][1]["additionalProperties"], json!(false));
    assert!(s["oneOf"][0].get("additionalProperties").is_none());
    assert!(
        s.get("additionalProperties").is_none(),
        "the root has no properties"
    );
}
