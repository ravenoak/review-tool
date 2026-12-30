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

/// Each enum of the model: every variant, serialized by itself, is allowed by
/// the schema of its type, and the list of variants is the schema's list. Values
/// that the fixtures never emit are checked here (Task 46).
#[cfg(test)]
mod tests {
    use serde::Serialize;
    use serde_json::{Value, json};

    use review_testkit::schema_check::{close, validate};

    use super::model_schema;
    use crate::Tier;
    use crate::model::classify::Flag;
    use crate::model::graph::{
        BlockKind, ClauseFields, ClauseMatch, ClauseRelation, ClauseVia, Container, DocState, Edge,
        EdgeKind, Modal, Node, NodeKind, Provenance, Scope, Span, SpanSide, SymKind, SymbolFields,
        Wording, WordingClass, WordingRule, WordingSignal,
    };
    use crate::model::language::Language;
    use crate::model::{ChangeKind, Config, ContentKind, Reason};

    /// The printed schema with every object closed, as the conformance tests use it.
    fn closed() -> Value {
        let mut schema: Value = serde_json::from_str(&model_schema()).expect("valid JSON");
        close(&mut schema);
        schema
    }

    /// A schema for one type: a `$ref` to its `$defs` entry, with all the entries.
    fn of(root: &Value, name: &str) -> Value {
        json!({"$ref": format!("#/$defs/{name}"), "$defs": root["$defs"]})
    }

    /// The names an enum's schema lists. A plain enum has an `enum`. The five whose
    /// variants have doc comments are a `oneOf` of one `enum` and some `const`s.
    fn listed(root: &Value, name: &str) -> Vec<String> {
        let def = &root["$defs"][name];
        let branches: Vec<&Value> = match def.get("oneOf").and_then(Value::as_array) {
            Some(alts) => alts.iter().collect(),
            None => vec![def],
        };
        let mut out = Vec::new();
        for branch in branches {
            if let Some(names) = branch.get("enum").and_then(Value::as_array) {
                out.extend(names.iter().map(|n| n.as_str().expect("a name").to_owned()));
            } else if let Some(name) = branch.get("const").and_then(Value::as_str) {
                out.push(name.to_owned());
            } else {
                panic!("{name}: a branch that is not an enum value: {branch}");
            }
        }
        out
    }

    fn check_enum<T: Serialize>(name: &str, all: &[T]) {
        let root = closed();
        let one = of(&root, name);
        let mut seen = Vec::new();
        for variant in all {
            let value = serde_json::to_value(variant).expect("serializes");
            validate(&one, &value).unwrap_or_else(|e| panic!("{name}: {e}"));
            seen.push(
                value
                    .as_str()
                    .expect("a unit variant is a string")
                    .to_owned(),
            );
        }
        let (mut seen, mut want) = (seen, listed(&root, name));
        seen.sort();
        want.sort();
        assert_eq!(
            seen, want,
            "{name}::ALL and the schema list different values: add the new variant to ALL"
        );
    }

    macro_rules! enum_test {
        ($test:ident, $ty:ident) => {
            #[test]
            fn $test() {
                check_enum(stringify!($ty), $ty::ALL);
            }
        };
    }

    enum_test!(every_block_kind_is_allowed, BlockKind);
    enum_test!(every_change_kind_is_allowed, ChangeKind);
    enum_test!(every_clause_relation_is_allowed, ClauseRelation);
    enum_test!(every_clause_via_is_allowed, ClauseVia);
    enum_test!(every_container_is_allowed, Container);
    enum_test!(every_content_kind_is_allowed, ContentKind);
    enum_test!(every_doc_state_is_allowed, DocState);
    enum_test!(every_edge_kind_is_allowed, EdgeKind);
    enum_test!(every_flag_is_allowed, Flag);
    enum_test!(every_language_is_allowed, Language);
    enum_test!(every_node_kind_is_allowed, NodeKind);
    enum_test!(every_provenance_is_allowed, Provenance);
    enum_test!(every_reason_is_allowed, Reason);
    enum_test!(every_scope_is_allowed, Scope);
    enum_test!(every_span_side_is_allowed, SpanSide);
    enum_test!(every_sym_kind_is_allowed, SymKind);
    enum_test!(every_tier_is_allowed, Tier);
    enum_test!(every_wording_class_is_allowed, WordingClass);
    enum_test!(every_wording_rule_is_allowed, WordingRule);

    /// The guard that no enum of the schema goes untested: a new enum type in the
    /// model shows up in `$defs` and fails here until a test and an `ALL` list
    /// exist for it.
    #[test]
    fn every_enum_in_the_schema_has_a_variant_test() {
        let root = closed();
        let mut enums: Vec<&str> = root["$defs"]
            .as_object()
            .expect("$defs")
            .iter()
            .filter(|(_, def)| def.get("enum").is_some() || def.get("oneOf").is_some())
            .map(|(name, _)| name.as_str())
            .collect();
        enums.sort_unstable();
        assert_eq!(
            enums,
            [
                "BlockKind",
                "ChangeKind",
                "ClauseRelation",
                "ClauseVia",
                "Container",
                "ContentKind",
                "DocState",
                "EdgeKind",
                "Flag",
                "Language",
                "NodeKind",
                "Provenance",
                "Reason",
                "Scope",
                "SpanSide",
                "SymKind",
                "Tier",
                "WordingClass",
                "WordingRule",
            ],
            "an enum was added to or removed from the model: give it an ALL list and a test above"
        );
    }

    fn valid_for<T: Serialize>(name: &str, value: &T) {
        let root = closed();
        let json = serde_json::to_value(value).expect("serializes");
        validate(&of(&root, name), &json).unwrap_or_else(|e| panic!("{name}: {e}: {json}"));
    }

    fn config(reason: Option<Reason>, error: Option<&str>) -> Config {
        Config {
            source: "builtin".to_owned(),
            path: ".review-tool/config.toml".to_owned(),
            oid: Some("0".repeat(40)),
            reason,
            error: error.map(str::to_owned),
        }
    }

    #[test]
    fn a_config_with_a_reason_is_allowed() {
        valid_for("Config", &config(Some(Reason::TooLarge), None));
    }

    #[test]
    fn a_config_with_an_error_is_allowed() {
        valid_for("Config", &config(None, Some("unknown_key")));
    }

    #[test]
    fn a_config_with_neither_is_allowed_and_writes_neither_key() {
        let plain = config(None, None);
        valid_for("Config", &plain);
        let json = serde_json::to_value(&plain).expect("serializes");
        assert!(json.get("reason").is_none() && json.get("error").is_none());
    }

    fn governs_edge(scope: Scope) -> Edge {
        let span = Span {
            file: 0,
            side: SpanSide::New,
            start: 0,
            len: 1,
        };
        Edge::new(
            EdgeKind::Governs,
            "a".repeat(64),
            "b".repeat(64),
            Provenance::Deterministic,
            vec![span],
            1,
            Some(scope),
        )
        .expect("a governs edge with a scope")
    }

    #[test]
    fn a_governs_edge_with_each_scope_is_allowed() {
        valid_for("Edge", &governs_edge(Scope::Directory));
        valid_for("Edge", &governs_edge(Scope::Glob));
    }

    fn doc_node(state: DocState) -> Node {
        Node {
            kind: NodeKind::Doc,
            id: "c".repeat(64),
            path: "docs/guide.md".to_owned(),
            path_bytes_hex: "646f63732f67756964652e6d64".to_owned(),
            state,
            symbol: None,
            clause: None,
        }
    }

    #[test]
    fn a_deleted_doc_node_is_allowed() {
        valid_for("Node", &doc_node(DocState::Deleted));
    }

    #[test]
    fn a_removed_symbol_node_is_allowed() {
        let mut node = doc_node(DocState::Removed);
        node.kind = NodeKind::ChangedSymbol;
        node.symbol = Some(SymbolFields {
            name: "convert".to_owned(),
            name_bytes_hex: "636f6e76657274".to_owned(),
            symbol_kind: SymKind::Function,
            lang: Language::Python,
            side: SpanSide::Old,
            start: 0,
            len: 3,
        });
        valid_for("Node", &node);
    }

    fn clause_node(state: DocState, cut: Option<bool>) -> Node {
        let side = if state == DocState::Removed {
            SpanSide::Old
        } else {
            SpanSide::New
        };
        Node {
            kind: NodeKind::Clause,
            id: "d".repeat(64),
            path: "docs/adr/0100-example.md".to_owned(),
            path_bytes_hex: "646f63732f6164722f303130302d6578616d706c652e6d64".to_owned(),
            state,
            symbol: None,
            clause: Some(ClauseFields {
                side,
                block_kind: BlockKind::TableRow,
                containers: vec![Container::BlockQuote, Container::ListItem],
                heading_path: vec!["Status".to_owned()],
                heading_path_hex: vec!["537461747573".to_owned()],
                heading_cut: cut,
                text_digest: "e".repeat(64),
                span: Span {
                    file: 0,
                    side,
                    start: 3,
                    len: 2,
                },
                byte_start: 12,
                byte_len: 30,
                wording: None,
            }),
        }
    }

    #[test]
    fn a_clause_node_of_each_state_is_allowed() {
        valid_for("Node", &clause_node(DocState::Added, None));
        valid_for("Node", &clause_node(DocState::Removed, Some(true)));
    }

    #[test]
    fn a_clause_node_writes_its_fields_in_order_and_heading_cut_only_when_set() {
        let keys = |node: &Node| -> Vec<String> {
            serde_json::to_value(node)
                .expect("serializes")
                .as_object()
                .expect("an object")
                .keys()
                .cloned()
                .collect()
        };
        let mut want = vec![
            "kind",
            "id",
            "path",
            "path_bytes_hex",
            "state",
            "side",
            "block_kind",
            "containers",
            "heading_path",
            "heading_path_hex",
            "text_digest",
            "span",
            "byte_start",
            "byte_len",
        ];
        // serde_json keeps keys sorted, so compare as sets of names.
        let mut got = keys(&clause_node(DocState::Added, None));
        got.sort();
        want.sort_unstable();
        assert_eq!(got, want);
        let mut got = keys(&clause_node(DocState::Added, Some(true)));
        got.sort();
        want.push("heading_cut");
        want.sort_unstable();
        assert_eq!(got, want);
        // The text order of the JSON is the order of the fields.
        let text = serde_json::to_string(&clause_node(DocState::Added, Some(true))).expect("json");
        let order = [
            "\"kind\"",
            "\"id\"",
            "\"path\"",
            "\"path_bytes_hex\"",
            "\"state\"",
            "\"side\"",
            "\"block_kind\"",
            "\"containers\"",
            "\"heading_path\"",
            "\"heading_path_hex\"",
            "\"heading_cut\"",
            "\"text_digest\"",
            "\"span\"",
            "\"byte_start\"",
            "\"byte_len\"",
        ];
        let at: Vec<usize> = order
            .iter()
            .map(|k| text.find(k).unwrap_or_else(|| panic!("no {k} in {text}")))
            .collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{text}");
    }

    /// A wording that uses every field.
    fn full_wording() -> Wording {
        Wording {
            classes: vec![WordingClass::Rescoped],
            rules: vec![WordingRule::ScopeCondition, WordingRule::ScopeReference],
            confidence_milli: Some(600),
            modals: vec![Modal {
                start: 14,
                len: 4,
                entry: "caps.must".to_owned(),
                confidence_milli: 1000,
            }],
            modals_cut: Some(true),
            signals: vec![WordingSignal {
                rule: WordingRule::ScopeCondition,
                side: SpanSide::Old,
                start: 20,
                len: 2,
            }],
        }
    }

    #[test]
    fn a_clause_node_with_wording_is_allowed_and_writes_wording_last() {
        let mut node = clause_node(DocState::Modified, None);
        node.clause.as_mut().expect("fields").wording = Some(full_wording());
        valid_for("Node", &node);
        valid_for("Wording", &full_wording());
        let text = serde_json::to_string(&node).expect("json");
        let at = |k: &str| text.find(k).unwrap_or_else(|| panic!("no {k} in {text}"));
        assert!(at("\"byte_len\"") < at("\"wording\""), "{text}");
        // A node with no wording writes no `wording` key.
        let plain = serde_json::to_string(&clause_node(DocState::Added, None)).expect("json");
        assert!(!plain.contains("wording"), "{plain}");
        // Modals and signals are present even when empty.
        let mut empty = full_wording();
        empty.classes.clear();
        empty.rules.clear();
        empty.confidence_milli = None;
        empty.modals.clear();
        empty.modals_cut = None;
        empty.signals.clear();
        valid_for("Wording", &empty);
        let json = serde_json::to_value(&empty).expect("json");
        assert_eq!(
            json,
            json!({"classes": [], "rules": [], "modals": [], "signals": []})
        );
    }

    #[test]
    fn the_closed_schema_refuses_an_unknown_key_in_a_wording_and_a_null_for_an_optional_one() {
        let root = closed();
        let good = serde_json::to_value(full_wording()).expect("json");
        validate(&of(&root, "Wording"), &good).expect("the full wording is valid");
        let mut with_extra = good.clone();
        with_extra["verdict"] = json!("same");
        assert!(validate(&of(&root, "Wording"), &with_extra).is_err());
        let mut modal = good.clone();
        modal["modals"][0]["text"] = json!("must");
        assert!(validate(&of(&root, "Wording"), &modal).is_err());
        let mut signal = good.clone();
        signal["signals"][0]["text"] = json!("if");
        assert!(validate(&of(&root, "Wording"), &signal).is_err());
        let mut null = good.clone();
        null["confidence_milli"] = Value::Null;
        assert!(validate(&of(&root, "Wording"), &null).is_err());
        let mut null = good.clone();
        null["modals_cut"] = Value::Null;
        assert!(validate(&of(&root, "Wording"), &null).is_err());
        let mut class = good;
        class["classes"] = json!(["better"]);
        assert!(validate(&of(&root, "Wording"), &class).is_err());
    }

    #[test]
    fn an_in_clause_edge_is_allowed_and_takes_only_the_deterministic_provenance() {
        let span = Span {
            file: 0,
            side: SpanSide::New,
            start: 3,
            len: 2,
        };
        let make = |p| {
            Edge::new(
                EdgeKind::InClause,
                "a".repeat(64),
                "b".repeat(64),
                p,
                vec![span],
                1,
                None,
            )
        };
        let edge = make(Provenance::Deterministic).expect("a deterministic in_clause edge");
        valid_for("Edge", &edge);
        assert!(make(Provenance::Approximate).is_none());
        assert!(make(Provenance::Inferred).is_none());
        // `in_clause` takes no scope.
        assert!(
            Edge::new(
                EdgeKind::InClause,
                "a".repeat(64),
                "b".repeat(64),
                Provenance::Deterministic,
                vec![span],
                1,
                Some(Scope::Glob),
            )
            .is_none()
        );
        assert_eq!(
            serde_json::to_value(EdgeKind::InClause).expect("json"),
            json!("in_clause")
        );
    }

    #[test]
    fn a_clause_matches_edge_is_allowed_with_its_matched_field() {
        let spans = vec![
            Span {
                file: 0,
                side: SpanSide::Old,
                start: 3,
                len: 2,
            },
            Span {
                file: 0,
                side: SpanSide::New,
                start: 4,
                len: 2,
            },
        ];
        let edge = Edge::new_match(
            "a".repeat(64),
            "b".repeat(64),
            Provenance::Approximate,
            spans,
            ClauseMatch {
                via: ClauseVia::Label,
                similarity_milli: 420,
                text_equal: false,
                relation: ClauseRelation::Reordered,
                ambiguous: true,
            },
        )
        .expect("an approximate clause_matches edge");
        valid_for("Edge", &edge);
        valid_for("ClauseMatch", &edge.matched.expect("matched"));
        // The closed schema refuses a `matched` key it does not know.
        let mut json = serde_json::to_value(&edge).expect("json");
        json["matched"]["verdict"] = json!("same");
        let root = closed();
        assert!(validate(&of(&root, "Edge"), &json).is_err());
        let mut json = serde_json::to_value(&edge).expect("json");
        json["matched"]["via"] = json!("sentence");
        assert!(validate(&of(&root, "Edge"), &json).is_err());
    }

    #[test]
    fn the_new_values_have_their_json_names() {
        assert_eq!(
            serde_json::to_value(Reason::ClauseBudgetExceeded).expect("json"),
            json!("clause_budget_exceeded")
        );
        assert_eq!(
            serde_json::to_value(NodeKind::Clause).expect("json"),
            json!("clause")
        );
        assert_eq!(
            serde_json::to_value(BlockKind::CodeBlock).expect("json"),
            json!("code_block")
        );
        assert_eq!(
            serde_json::to_value(Container::FootnoteDefinition).expect("json"),
            json!("footnote_definition")
        );
    }
}
