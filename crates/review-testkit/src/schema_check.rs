//! A small JSON Schema validator for the tests (ADR 0028). It is test support:
//! no product code calls it, and no crate but a test uses it.
//!
//! It knows the 11 keywords that the schema of the model uses (`type`, `const`,
//! `enum`, `minimum`, `maximum`, `required`, `properties`, `additionalProperties`
//! with the value `false`, `items`, `oneOf`, local `$ref`) and the annotations
//! `$schema`, `title`, `description` and `$defs`. Anything else is an error, not
//! a skip: a schemars upgrade that starts to emit `anyOf` or `format` fails a
//! test instead of passing unchecked. The same goes for a `$ref` that is not a
//! local pointer or points at nothing. Nesting is cut off at `MAX_DEPTH`, so a
//! `$ref` cycle or a deep instance is an error and not a stack overflow.
//!
//! The schema is trusted: it is ours. A schema with many `oneOf` branches that
//! refer to themselves is bounded in depth but not in work.

use serde_json::Value;

/// The deepest nesting of schema and instance that is followed.
const MAX_DEPTH: usize = 64;

/// Keywords that check an instance.
const KEYWORDS: [&str; 11] = [
    "type",
    "const",
    "enum",
    "minimum",
    "maximum",
    "required",
    "properties",
    "additionalProperties",
    "items",
    "oneOf",
    "$ref",
];

/// Keywords that only describe. `$defs` holds the targets of `$ref`.
const ANNOTATIONS: [&str; 4] = ["$schema", "title", "description", "$defs"];

/// Checks `instance` against `schema`. The error names the path of the first bad
/// value (`$.hunks[0].tier`) and says what is wrong with it.
pub fn validate(schema: &Value, instance: &Value) -> Result<(), String> {
    check_schema(schema, schema, "#", 0)?;
    check(schema, schema, instance, "$", 0)
}

/// Sets `additionalProperties: false` on every object schema that has
/// `properties`, so that a key the schema does not list is an error. It looks
/// only where a schema can be (`properties`, `$defs`, `items`, `oneOf`), so a
/// field called `properties` is a field, and a `$defs` container, an enum or a
/// branch that is not an object gets nothing.
pub fn close(schema: &mut Value) {
    let Some(map) = schema.as_object_mut() else {
        return;
    };
    if map.contains_key("properties") {
        map.insert("additionalProperties".to_owned(), Value::Bool(false));
    }
    for key in ["properties", "$defs"] {
        if let Some(Value::Object(children)) = map.get_mut(key) {
            children.values_mut().for_each(close);
        }
    }
    if let Some(items) = map.get_mut("items") {
        close(items);
    }
    if let Some(Value::Array(branches)) = map.get_mut("oneOf") {
        branches.iter_mut().for_each(close);
    }
}

/// A prefix of `value` as JSON, for a message.
fn show(value: &Value) -> String {
    let text = value.to_string();
    match text.char_indices().nth(60) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

/// The schema itself, walked once and whole: an unknown keyword, a `$ref` that is
/// not local or points at nothing, and `additionalProperties` other than `false`
/// are errors, wherever they are, reached or not.
fn check_schema(root: &Value, schema: &Value, at: &str, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("schema {at}: nested deeper than {MAX_DEPTH}"));
    }
    let map = schema
        .as_object()
        .ok_or_else(|| format!("schema {at}: not an object: {}", show(schema)))?;
    for (key, value) in map {
        let here = format!("{at}/{key}");
        match key.as_str() {
            "properties" | "$defs" => {
                let children = value
                    .as_object()
                    .ok_or_else(|| format!("schema {here}: not an object"))?;
                for (name, child) in children {
                    check_schema(root, child, &format!("{here}/{name}"), depth + 1)?;
                }
            }
            "items" => check_schema(root, value, &here, depth + 1)?,
            "oneOf" => {
                let branches = value
                    .as_array()
                    .ok_or_else(|| format!("schema {here}: not an array"))?;
                for (i, branch) in branches.iter().enumerate() {
                    check_schema(root, branch, &format!("{here}/{i}"), depth + 1)?;
                }
            }
            "$ref" => {
                let found = value
                    .as_str()
                    .and_then(|r| r.strip_prefix('#'))
                    .and_then(|pointer| root.pointer(pointer));
                if !found.is_some_and(Value::is_object) {
                    return Err(format!(
                        "schema {here}: {} is not a local $ref to an object",
                        show(value)
                    ));
                }
            }
            "additionalProperties" if *value != Value::Bool(false) => {
                return Err(format!(
                    "schema {here}: only additionalProperties: false is supported"
                ));
            }
            k if KEYWORDS.contains(&k) || ANNOTATIONS.contains(&k) => {}
            k => return Err(format!("schema {at}: unknown keyword {k:?}")),
        }
    }
    Ok(())
}

fn type_is(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|n| n.fract() == 0.0)
        }
        _ => false,
    }
}

/// Checks `instance` at `path` against the object `schema`, keyword by keyword.
fn check(
    root: &Value,
    schema: &Value,
    instance: &Value,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("{path}: nested deeper than {MAX_DEPTH}"));
    }
    let map = schema
        .as_object()
        .ok_or_else(|| format!("{path}: the schema here is not an object"))?;
    for (key, want) in map {
        match key.as_str() {
            "$ref" => {
                let target = want
                    .as_str()
                    .and_then(|r| r.strip_prefix('#'))
                    .and_then(|pointer| root.pointer(pointer))
                    .ok_or_else(|| format!("{path}: unresolved $ref {}", show(want)))?;
                check(root, target, instance, path, depth + 1)?;
            }
            "type" => {
                let names: Vec<&str> = match want {
                    Value::String(name) => vec![name],
                    Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
                    _ => Vec::new(),
                };
                if !names.iter().any(|name| type_is(name, instance)) {
                    return Err(format!(
                        "{path}: expected type {want}, found {}",
                        show(instance)
                    ));
                }
            }
            "const" if instance != want => {
                return Err(format!(
                    "{path}: {} was expected, found {}",
                    show(want),
                    show(instance)
                ));
            }
            "enum"
                if !want
                    .as_array()
                    .is_some_and(|names| names.contains(instance)) =>
            {
                return Err(format!(
                    "{path}: {} is not one of {}",
                    show(instance),
                    show(want)
                ));
            }
            "minimum" | "maximum" => {
                let limit = want
                    .as_f64()
                    .ok_or_else(|| format!("{path}: {key} is not a number"))?;
                if let Some(n) = instance.as_f64() {
                    let (below, above) = (n < limit, n > limit);
                    if (key == "minimum" && below) || (key == "maximum" && above) {
                        return Err(format!("{path}: {n} is past the {key} {limit}"));
                    }
                }
            }
            "required" => {
                if let Some(fields) = instance.as_object() {
                    let names = want
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str);
                    for name in names {
                        if !fields.contains_key(name) {
                            return Err(format!("{path}: missing required field {name:?}"));
                        }
                    }
                }
            }
            "properties" => {
                if let (Some(fields), Some(subs)) = (instance.as_object(), want.as_object()) {
                    for (name, sub) in subs {
                        if let Some(value) = fields.get(name) {
                            check(root, sub, value, &format!("{path}.{name}"), depth + 1)?;
                        }
                    }
                }
            }
            "additionalProperties" => {
                if let Some(fields) = instance.as_object() {
                    let known = map.get("properties").and_then(Value::as_object);
                    if let Some(name) = fields
                        .keys()
                        .find(|k| !known.is_some_and(|m| m.contains_key(*k)))
                    {
                        return Err(format!(
                            "{path}.{name}: a field that the schema does not list"
                        ));
                    }
                }
            }
            "items" => {
                for (i, item) in instance.as_array().into_iter().flatten().enumerate() {
                    check(root, want, item, &format!("{path}[{i}]"), depth + 1)?;
                }
            }
            "oneOf" => {
                let branches = want.as_array().map_or(&[][..], Vec::as_slice);
                let matches = branches
                    .iter()
                    .filter(|b| check(root, b, instance, path, depth + 1).is_ok())
                    .count();
                if matches != 1 {
                    let count = match matches {
                        0 => "none".to_owned(),
                        n => format!("{n} alternatives"),
                    };
                    return Err(format!(
                        "{path}: {} must match exactly one of {} alternatives, and matches {count}",
                        show(instance),
                        branches.len()
                    ));
                }
            }
            // An annotation, or a keyword that `check_schema` already accepted.
            _ => {}
        }
    }
    Ok(())
}
