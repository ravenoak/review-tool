//! The JSON Schema of the model (ADR 0028, R93).

use schemars::generate::SchemaSettings;
use schemars::transform::RestrictFormats;

use crate::model::Model;

/// The JSON Schema (draft 2020-12) of the model JSON, as pretty JSON with two
/// spaces of indent and one trailing newline, like the model itself.
///
/// The settings are fixed, because each one changes what the schema says:
/// - `for_serialize()` describes what the engine writes. The default describes
///   what a type reads, and drops from `required` every `Option` field that the
///   engine always writes.
/// - `RestrictFormats` removes the `format` names that schemars invents for
///   integers (`uint`, `uint16`, `uint32`), which are not standard.
///
/// The text depends on the types, their doc comments (the `description`s) and
/// the pinned schemars. It uses no clock, no map with random order and no
/// input, so every run gives the same bytes (I5). The schema stays open: it has
/// no `additionalProperties: false`, because after the freeze the model only
/// grows by adding fields (ADR 0012).
pub fn model_schema() -> String {
    let settings = SchemaSettings::draft2020_12()
        .for_serialize()
        .with_transform(RestrictFormats::default());
    let schema = settings.into_generator().into_root_schema_for::<Model>();
    // A schema is JSON values only, so this cannot fail.
    let mut json = serde_json::to_string_pretty(&schema).expect("the schema serializes as JSON");
    json.push('\n');
    json
}
