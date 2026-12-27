//! Symbol facts read from the tree of a clean parse (R75, ADR 0025).
//!
//! `collect` runs inside the closure of `Parsers::parse_with`, next to
//! `facts::extract`, so the tree is walked inside the one parse of the side
//! (R62) and what it finds is copied out as plain data:
//!
//! * the definitions (R75): functions, types, constants, macros, modules and
//!   classes, each with its name range, its lines and the lines of its header;
//! * an index of every identifier leaf of at most `MAX_NAME_BYTES` bytes: a
//!   16-byte record with a hash that only filters, the byte offset, the
//!   enclosing definition and a class (R78) that says what kind of mention it
//!   is. The names themselves are not copied.
//!
//! The walk is a `TreeCursor` loop and never recurses: a 1 MiB file reaches
//! depth 524,289 (R60). It never asks a node for its parent or a sibling: those
//! climb from the root, so one call costs the depth of the tree and 30,000
//! nested modules followed by 30,000 uses take 900 million steps (U1 of the
//! spike). Two stacks stand in for them:
//!
//! * the open definitions, `(end byte, ordinal)`, popped when `end <= start of
//!   the node visited`, give the enclosing definition of every leaf;
//! * the open ancestors, `(kind id, field id)`, give the class of a leaf from
//!   its parent's kind and field and its grandparent's kind.
//!
//! The walk counts the nodes it visits against the same `walk_cap` as the facts.
//! A side over it has no symbols (`symbols_walk`). The kind ids of a node are
//! valid only for the pinned grammar and are never stored.
use std::ops::Range;

use tree_sitter::Tree;

use super::facts::visit;
use super::language::Language;

/// The longest name, in bytes, that a definition or a record may have (R75). A
/// longer one is skipped: it can never be a changed name.
pub(crate) const MAX_NAME_BYTES: usize = 256;

/// The most definitions of one side (R75). Past it the side has no symbols.
pub(crate) const MAX_DEFS_PER_FILE: usize = 100_000;

/// The most test ranges of one side (R84).
pub(crate) const MAX_TEST_RANGES: usize = 1_024;

/// `Ident::enclosing` for an identifier that lies outside every definition.
pub(crate) const NO_ENCLOSING: u32 = u32::MAX;

/// What a definition is (R75, R77). It serializes as the `symbol_kind` of a
/// symbol node.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SymKind {
    Function,
    Struct,
    Enum,
    Union,
    Trait,
    Type,
    Const,
    Static,
    Macro,
    Module,
    Class,
}

#[cfg(test)]
impl SymKind {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[SymKind] = &[
        SymKind::Function,
        SymKind::Struct,
        SymKind::Enum,
        SymKind::Union,
        SymKind::Trait,
        SymKind::Type,
        SymKind::Const,
        SymKind::Static,
        SymKind::Macro,
        SymKind::Module,
        SymKind::Class,
    ];
}

impl SymKind {
    /// The text that serializes and enters a symbol id (R77).
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            SymKind::Function => "function",
            SymKind::Struct => "struct",
            SymKind::Enum => "enum",
            SymKind::Union => "union",
            SymKind::Trait => "trait",
            SymKind::Type => "type",
            SymKind::Const => "const",
            SymKind::Static => "static",
            SymKind::Macro => "macro",
            SymKind::Module => "module",
            SymKind::Class => "class",
        }
    }
}

/// One definition (R75).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Def {
    pub kind: SymKind,
    /// The bytes of the name in the source, without a Rust `r#` prefix.
    pub name: Range<u32>,
    pub start_byte: u32,
    pub end_byte: u32,
    /// The 0-based rows of the first and last line of the definition.
    pub first_row: u32,
    pub last_row: u32,
    /// How many lines the header has: from the first line to the line that holds
    /// the opening of the body (Rust: its `{` or `(`; Python: its `:`). All the
    /// lines of a definition without a body.
    pub header_rows: u32,
}

/// What an identifier is, for `uses` (R78).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// Never an edge: a name being defined or bound, a field not called.
    NoEdge,
    /// A method or attribute call.
    Member,
    /// A call, a type position, an import, a path segment, a decorator, a macro call.
    Path,
    /// Everything else: macro token trees, value uses.
    Other,
}

/// Where an identifier stands, for the kinds of definition that can fit it
/// (R78). The class says how sure an edge is. The position says which kinds of
/// symbol the use can name: a call names a function or a class, a type position
/// a type, and a use that is neither (a path segment, an import, a value) any.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Pos {
    /// The callee of a call, or a decorator.
    Call,
    /// A type position: a type annotation, an impl target, a base class.
    Type,
    /// The name of a macro call.
    Macro,
    /// Anything else. It fits every kind.
    Mention,
}

impl Pos {
    /// How many positions there are, for tables indexed by `Pos as usize`.
    pub(crate) const COUNT: usize = 4;

    /// Every position, in the order of `Pos as usize`.
    pub(crate) const ALL: [Pos; Pos::COUNT] = [Pos::Call, Pos::Type, Pos::Macro, Pos::Mention];

    /// Whether a use at this position can name a definition of `kind`: a call to
    /// a `struct` or a type position naming a `fn` is no edge (R78).
    pub(crate) fn fits(self, kind: SymKind) -> bool {
        match self {
            Pos::Mention => true,
            Pos::Call => matches!(kind, SymKind::Function | SymKind::Class),
            Pos::Type => matches!(
                kind,
                SymKind::Struct
                    | SymKind::Enum
                    | SymKind::Union
                    | SymKind::Trait
                    | SymKind::Type
                    | SymKind::Class
            ),
            Pos::Macro => kind == SymKind::Macro,
        }
    }
}

/// One identifier leaf (R75). 16 bytes. The hash is FNV-1a over the name and
/// only a filter: a hit is compared byte for byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ident {
    pub hash: u32,
    /// The byte offset of the name, after a Rust `r#`.
    pub start: u32,
    /// The ordinal of the innermost open definition, or `NO_ENCLOSING`.
    pub enclosing: u32,
    /// At most `MAX_NAME_BYTES`: a longer identifier gets no record.
    pub len: u16,
    pub class: Class,
    pub pos: Pos,
}

/// The symbols of one side of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Symbols {
    /// In the order the walk meets them: an outer definition before its inner ones.
    pub defs: Vec<Def>,
    /// In the order the walk meets them.
    pub idents: Vec<Ident>,
    /// A definition had no name, or a name over `MAX_NAME_BYTES`: `symbols_names`.
    pub names_skipped: bool,
    /// Rust only (R84): the byte ranges `(start, end)` from the start of an
    /// `attribute_item` that reads exactly `#[cfg(test)]` or `#[test]` to the end
    /// of the item that follows it, in source order, disjoint (an item inside an
    /// earlier range is not listed again), at most `MAX_TEST_RANGES`. Python has
    /// none.
    pub test_ranges: Vec<(u32, u32)>,
    /// Rust only (R83): the side had more than `MAX_TEST_RANGES` test items, so
    /// later test code may get in-file edges (`test_ranges_truncated`).
    pub test_ranges_cut: bool,
}

/// Where an identifier leaf sits, by the grammar's names (R78).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Site<'a> {
    /// The leaf's kind.
    pub leaf: &'a str,
    /// The leaf's field in its parent, or `""`.
    pub field: &'a str,
    pub parent: &'a str,
    /// The parent's field in the grandparent, or `""`.
    pub parent_field: &'a str,
    pub grand: &'a str,
}

/// One row of the class table (R78). An empty list matches anything. The first
/// row that matches decides, so a row with an exception comes before the row it
/// is an exception to.
struct Rule {
    leaf: &'static [&'static str],
    field: &'static [&'static str],
    parent: &'static [&'static str],
    parent_field: &'static [&'static str],
    grand: &'static [&'static str],
    class: Class,
}

const ANY: &[&str] = &[];

/// A row with the leaf, field and parent set, for the many rows that name nothing
/// else.
const fn row(
    field: &'static [&'static str],
    parent: &'static [&'static str],
    class: Class,
) -> Rule {
    Rule {
        leaf: ANY,
        field,
        parent,
        parent_field: ANY,
        grand: ANY,
        class,
    }
}

impl Rule {
    fn matches(&self, s: &Site) -> bool {
        let has = |set: &[&str], x: &str| set.is_empty() || set.contains(&x);
        has(self.field, s.field)
            && has(self.leaf, s.leaf)
            && has(self.parent_field, s.parent_field)
            && has(self.grand, s.grand)
            && has(self.parent, s.parent)
    }

    /// Every kind name and field name the row uses.
    #[cfg(test)]
    fn names(
        &self,
    ) -> (
        impl Iterator<Item = &'static str>,
        impl Iterator<Item = &'static str>,
    ) {
        let kinds = [self.leaf, self.parent, self.grand].into_iter().flatten();
        let fields = [self.field, self.parent_field].into_iter().flatten();
        (kinds.copied(), fields.copied())
    }
}

use Class::{Member, NoEdge, Other, Path};

/// Parents whose `name` field is the name being defined. A `scoped_identifier`
/// has a `name` field too, and that one is a use.
const RUST_DECLS: &[&str] = &[
    "function_item",
    "function_signature_item",
    "struct_item",
    "enum_item",
    "union_item",
    "trait_item",
    "type_item",
    "const_item",
    "static_item",
    "macro_definition",
    "mod_item",
    "associated_type",
    "enum_variant",
    "field_declaration",
    "const_parameter",
    "type_parameter",
    "type_binding",
    "extern_crate_declaration",
];

/// Parents of a pattern leaf: it binds a name, or names a field. A constant or a
/// unit variant in a pattern (`None =>`) looks the same and is a binding here.
const RUST_PATTERNS: &[&str] = &[
    "closure_parameters",
    "tuple_pattern",
    "slice_pattern",
    "mut_pattern",
    "ref_pattern",
    "reference_pattern",
    "or_pattern",
    "captured_pattern",
    "field_pattern",
    "shorthand_field_initializer",
];

/// Parents whose children are the segments of a path or the names of an import.
const RUST_PATHS: &[&str] = &[
    "scoped_identifier",
    "scoped_type_identifier",
    "scoped_use_list",
    "use_list",
    "use_wildcard",
    "use_declaration",
    "use_as_clause",
    "macro_invocation",
    "attribute",
];

/// The class table of Rust (R78), by tree-sitter-rust 0.24.2.
const RUST_RULES: &[Rule] = &[
    // A field is a field: not a mention of a name, unless it is called.
    Rule {
        leaf: &["field_identifier"],
        field: ANY,
        parent: &["field_expression"],
        parent_field: &["function"],
        grand: &["call_expression", "generic_function"],
        class: Member,
    },
    row(ANY, ANY, NoEdge).leaf_of(&["field_identifier", "shorthand_field_identifier"]),
    // A name being defined or bound.
    row(&["name"], RUST_DECLS, NoEdge),
    row(ANY, &["lifetime", "label"], NoEdge),
    row(&["alias"], &["use_as_clause"], NoEdge),
    row(ANY, RUST_PATTERNS, NoEdge),
    row(
        &["pattern"],
        &[
            "parameter",
            "let_declaration",
            "for_expression",
            "let_condition",
        ],
        NoEdge,
    ),
    row(&["condition"], &["match_pattern"], Other),
    row(ANY, &["match_pattern"], NoEdge),
    row(&["type"], &["tuple_struct_pattern"], Path),
    row(ANY, &["tuple_struct_pattern"], NoEdge),
    // A type position, a path, an import, a call, a macro call.
    row(ANY, ANY, Path).leaf_of(&["type_identifier"]),
    row(ANY, RUST_PATHS, Path),
    row(
        &["function"],
        &["call_expression", "generic_function"],
        Path,
    ),
];

/// Grandparents of the names in an import.
const PY_IMPORTS: &[&str] = &[
    "import_statement",
    "import_from_statement",
    "future_import_statement",
    "aliased_import",
    "relative_import",
];

/// The class table of Python (R78), by tree-sitter-python 0.25.0.
const PY_RULES: &[Rule] = &[
    row(
        &["name"],
        &[
            "function_definition",
            "class_definition",
            "keyword_argument",
            "default_parameter",
            "typed_default_parameter",
            "named_expression",
        ],
        NoEdge,
    ),
    row(
        ANY,
        &[
            "parameters",
            "lambda_parameters",
            "typed_parameter",
            "list_splat_pattern",
            "dictionary_splat_pattern",
            "splat_pattern",
            "tuple_pattern",
            "list_pattern",
            "pattern_list",
            "as_pattern_target",
            "global_statement",
            "nonlocal_statement",
        ],
        NoEdge,
    ),
    row(
        &["left"],
        &[
            "assignment",
            "augmented_assignment",
            "for_statement",
            "for_in_clause",
        ],
        NoEdge,
    ),
    row(&["alias"], &["aliased_import"], NoEdge),
    // `a.b()` calls `b`; `@a.b` names `b`; any other `a.b` reads a field.
    Rule {
        leaf: ANY,
        field: &["attribute"],
        parent: &["attribute"],
        parent_field: &["function"],
        grand: &["call"],
        class: Member,
    },
    Rule {
        leaf: ANY,
        field: &["attribute"],
        parent: &["attribute"],
        parent_field: ANY,
        grand: &["decorator"],
        class: Path,
    },
    row(&["attribute"], &["attribute"], NoEdge),
    row(&["function"], &["call"], Path),
    row(ANY, &["decorator", "type", "generic_type"], Path),
    Rule {
        leaf: ANY,
        field: ANY,
        parent: &["dotted_name"],
        parent_field: ANY,
        grand: PY_IMPORTS,
        class: Path,
    },
    Rule {
        leaf: ANY,
        field: ANY,
        parent: &["argument_list"],
        parent_field: ANY,
        grand: &["class_definition"],
        class: Path,
    },
];

impl Rule {
    /// The same row, for the leaf kinds in `leaf` only.
    const fn leaf_of(mut self, leaf: &'static [&'static str]) -> Rule {
        self.leaf = leaf;
        self
    }
}

/// The class of an identifier leaf (R78): the first row of the language's table
/// that matches, else `Other`. The tests pin each row against real source and
/// every name against the grammar.
pub(crate) fn class_of(lang: Language, site: &Site) -> Class {
    let rules = match lang {
        Language::Rust => RUST_RULES,
        Language::Python => PY_RULES,
    };
    rules
        .iter()
        .find(|r| r.matches(site))
        .map_or(Other, |r| r.class)
}

/// The position of an identifier leaf (R78), by the same site as `class_of`: a
/// callee, a type position, the name of a macro call, or anything else. The
/// path segment of a call (`m::f()`, `S::new()`) is a mention, because the
/// walk cannot tell which segment is the callee.
pub(crate) fn pos_of(lang: Language, site: &Site) -> Pos {
    match lang {
        Language::Rust => {
            if site.leaf == "type_identifier" {
                Pos::Type
            } else if site.parent == "macro_invocation" && site.field == "macro" {
                Pos::Macro
            } else if site.field == "function"
                && matches!(site.parent, "call_expression" | "generic_function")
            {
                Pos::Call
            } else {
                Pos::Mention
            }
        }
        Language::Python => {
            if (site.parent == "call" && site.field == "function") || site.parent == "decorator" {
                Pos::Call
            } else if matches!(site.parent, "type" | "generic_type")
                || (site.parent == "argument_list" && site.grand == "class_definition")
            {
                Pos::Type
            } else {
                Pos::Mention
            }
        }
    }
}

/// The kind names and field names `pos_of` reads, for the test that pins them
/// against the grammars.
#[cfg(test)]
fn pos_names(lang: Language) -> (&'static [&'static str], &'static [&'static str]) {
    match lang {
        Language::Rust => (
            &[
                "type_identifier",
                "macro_invocation",
                "call_expression",
                "generic_function",
            ],
            &["macro", "function"],
        ),
        Language::Python => (
            &[
                "call",
                "decorator",
                "type",
                "generic_type",
                "argument_list",
                "class_definition",
            ],
            &["function"],
        ),
    }
}

/// The definition kinds of a language, by the grammar's kind name.
fn def_kinds(lang: Language) -> &'static [(&'static str, SymKind)] {
    match lang {
        Language::Rust => &[
            ("function_item", SymKind::Function),
            ("struct_item", SymKind::Struct),
            ("enum_item", SymKind::Enum),
            ("union_item", SymKind::Union),
            ("trait_item", SymKind::Trait),
            ("type_item", SymKind::Type),
            ("const_item", SymKind::Const),
            ("static_item", SymKind::Static),
            ("macro_definition", SymKind::Macro),
            ("mod_item", SymKind::Module),
        ],
        Language::Python => &[
            ("function_definition", SymKind::Function),
            ("class_definition", SymKind::Class),
        ],
    }
}

/// The kinds of the leaves that are identifiers.
fn ident_kinds(lang: Language) -> &'static [&'static str] {
    match lang {
        Language::Rust => &[
            "identifier",
            "type_identifier",
            "field_identifier",
            "shorthand_field_identifier",
        ],
        Language::Python => &["identifier"],
    }
}

/// The kind names and field names the walk and the class table use, for the
/// test that pins them against the grammars.
#[cfg(test)]
fn table_names(lang: Language) -> (Vec<&'static str>, Vec<&'static str>) {
    let rules = match lang {
        Language::Rust => RUST_RULES,
        Language::Python => PY_RULES,
    };
    let mut kinds: Vec<&'static str> = def_kinds(lang).iter().map(|d| d.0).collect();
    kinds.extend(ident_kinds(lang));
    if lang == Language::Rust {
        kinds.extend(["attribute_item", "line_comment", "block_comment"]);
    }
    let mut fields = vec!["name", "body"];
    let (pos_kinds, pos_fields) = pos_names(lang);
    kinds.extend(pos_kinds);
    fields.extend(pos_fields);
    for r in rules {
        let (k, f) = r.names();
        kinds.extend(k);
        fields.extend(f);
    }
    (kinds, fields)
}

/// What a kind id is to the walk.
#[derive(Debug, Clone, Copy)]
enum Role {
    Nothing,
    Def(SymKind),
    Ident,
    /// A Rust `attribute_item`: a test range starts after one that reads
    /// `#[cfg(test)]` or `#[test]`.
    Attribute,
    /// A Rust comment: it may stand between an attribute and its item.
    Comment,
}

/// The names and roles of the kind ids of one grammar, built once for a walk.
struct Table<'l> {
    roles: Vec<Role>,
    kinds: Vec<&'l str>,
    /// Indexed by field id; index 0 is no field.
    fields: Vec<&'l str>,
}

impl<'l> Table<'l> {
    fn new(lang: Language, language: &'l tree_sitter::Language) -> Table<'l> {
        let (defs, idents) = (def_kinds(lang), ident_kinds(lang));
        let count = language.node_kind_count();
        let mut roles = Vec::with_capacity(count);
        let mut kinds = Vec::with_capacity(count);
        for id in 0..count {
            let name = u16::try_from(id)
                .ok()
                .and_then(|id| language.node_kind_for_id(id).map(|n| (id, n)))
                .filter(|&(id, _)| language.node_kind_is_named(id))
                .map_or("", |(_, n)| n);
            kinds.push(name);
            roles.push(
                if let Some(&(_, k)) = defs.iter().find(|(n, _)| *n == name) {
                    Role::Def(k)
                } else if idents.contains(&name) {
                    Role::Ident
                } else if lang == Language::Rust && name == "attribute_item" {
                    Role::Attribute
                } else if lang == Language::Rust && matches!(name, "line_comment" | "block_comment")
                {
                    Role::Comment
                } else {
                    Role::Nothing
                },
            );
        }
        let mut fields = vec![""];
        for id in 1..=language.field_count() {
            let name = u16::try_from(id)
                .ok()
                .and_then(|id| language.field_name_for_id(id))
                .unwrap_or("");
            fields.push(name);
        }
        Table {
            roles,
            kinds,
            fields,
        }
    }

    fn role(&self, kind: u16) -> Role {
        self.roles
            .get(usize::from(kind))
            .copied()
            .unwrap_or(Role::Nothing)
    }

    fn kind(&self, kind: u16) -> &'l str {
        self.kinds.get(usize::from(kind)).copied().unwrap_or("")
    }

    fn field(&self, field: u16) -> &'l str {
        self.fields.get(usize::from(field)).copied().unwrap_or("")
    }
}

/// FNV-1a over the bytes of a name.
fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |h, &b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// The bytes of a name and where they start, without a Rust `r#` prefix. `None`
/// if the range is not in the source.
fn name_bytes(lang: Language, src: &[u8], start: usize, end: usize) -> Option<(usize, &[u8])> {
    let bytes = src.get(start..end)?;
    match bytes.strip_prefix(b"r#") {
        Some(rest) if lang == Language::Rust && !rest.is_empty() => {
            Some((start.saturating_add(2), rest))
        }
        _ => Some((start, bytes)),
    }
}

/// The symbols of a clean tree, and whether the index was cut at `max_idents`
/// records, or `None` when the walk passes `cap` nodes or finds more than
/// `MAX_DEFS_PER_FILE` definitions.
pub(crate) fn collect(
    lang: Language,
    tree: &Tree,
    src: &[u8],
    cap: u64,
    max_idents: usize,
) -> Option<(Symbols, bool)> {
    collect_counted(lang, tree, src, cap, max_idents).0
}

/// `collect`, and the number of nodes visited, so a test can hold it to the cap.
/// The count never passes `cap`.
pub(crate) fn collect_counted(
    lang: Language,
    tree: &Tree,
    src: &[u8],
    cap: u64,
    max_idents: usize,
) -> (Option<(Symbols, bool)>, u64) {
    let mut nodes = 0u64;
    let got = walk(lang, tree, src, cap, max_idents, &mut nodes);
    (got, nodes)
}

/// The iterative walk.
fn walk(
    lang: Language,
    tree: &Tree,
    src: &[u8],
    cap: u64,
    max_idents: usize,
    nodes: &mut u64,
) -> Option<(Symbols, bool)> {
    let language = tree.language();
    let table = Table::new(lang, &language);
    let name_field = language.field_id_for_name("name")?.get();
    let body_field = language.field_id_for_name("body")?.get();
    let mut out = Symbols {
        defs: Vec::new(),
        idents: Vec::new(),
        names_skipped: false,
        test_ranges: Vec::new(),
        test_ranges_cut: false,
    };
    let mut cut = false;
    // The open definitions, `(end byte, ordinal)`, innermost last.
    let mut open: Vec<(u32, u32)> = Vec::new();
    // The ancestors of the node being visited, `(kind id, field id)`, the root
    // first. Never empty.
    let mut path: Vec<(u16, u16)> = vec![(tree.root_node().kind_id(), 0)];
    // The depth (`path.len()`) and the start byte of a test attribute whose item
    // has not come yet (R84). The item is the next sibling that is not an
    // attribute or a comment: a node at that depth. A node above it means the
    // attribute had no item. The range starts at the attribute, so a hunk on the
    // attribute line is test code.
    let mut test_attr: Option<(usize, usize)> = None;
    visit(nodes, cap)?;
    let mut cursor = tree.walk();
    if !cursor.goto_first_child() {
        return Some((out, cut));
    }
    'walk: loop {
        let node = cursor.node();
        visit(nodes, cap)?;
        let start = node.start_byte();
        // A definition ends before any node that starts at or after its end.
        while open.last().is_some_and(|&(end, _)| end as usize <= start) {
            open.pop();
        }
        let kind = node.kind_id();
        let field = cursor.field_id().map_or(0, std::num::NonZero::get);
        let role = table.role(kind);
        let depth = path.len();
        if test_attr.is_some_and(|(d, _)| depth < d) {
            test_attr = None;
        }
        if let Some((_, attr_start)) = test_attr.filter(|&(d, _)| d == depth)
            && !matches!(role, Role::Attribute | Role::Comment)
        {
            test_attr = None;
            // Sorted by start, so an item inside the last range is inside it.
            let covered = out
                .test_ranges
                .last()
                .is_some_and(|&(_, end)| end as usize > attr_start);
            if !covered && out.test_ranges.len() >= MAX_TEST_RANGES {
                out.test_ranges_cut = true;
            } else if !covered {
                out.test_ranges.push((
                    u32::try_from(attr_start).ok()?,
                    u32::try_from(node.end_byte()).ok()?,
                ));
            }
        }
        match role {
            Role::Nothing | Role::Comment => {}
            Role::Attribute => {
                let text = src.get(start..node.end_byte()).map(<[u8]>::trim_ascii);
                if text == Some(b"#[cfg(test)]") || text == Some(b"#[test]") {
                    test_attr.get_or_insert((depth, start));
                }
            }
            Role::Def(sym) => {
                let body = node.child_by_field_id(body_field);
                // `mod m;` only names a file.
                if !(sym == SymKind::Module && body.is_none()) {
                    let name = node
                        .child_by_field_id(name_field)
                        .and_then(|n| name_bytes(lang, src, n.start_byte(), n.end_byte()))
                        .filter(|(_, b)| b.len() <= MAX_NAME_BYTES);
                    if let Some((name_start, name)) = name {
                        if out.defs.len() >= MAX_DEFS_PER_FILE {
                            return None;
                        }
                        let first = node.start_position();
                        let end = node.end_position();
                        // A node that ends at the start of a line holds the line
                        // break, not the line after it.
                        let last_row = if end.column == 0 && end.row > first.row {
                            end.row - 1
                        } else {
                            end.row
                        };
                        let header_last = match (&body, lang) {
                            (None, _) => last_row,
                            (Some(b), Language::Rust) => b.start_position().row,
                            (Some(b), Language::Python) => colon_row(&node, b),
                        };
                        let ordinal = u32::try_from(out.defs.len()).ok()?;
                        let end_byte = u32::try_from(node.end_byte()).ok()?;
                        out.defs.push(Def {
                            kind: sym,
                            name: u32::try_from(name_start).ok()?
                                ..u32::try_from(name_start + name.len()).ok()?,
                            start_byte: u32::try_from(start).ok()?,
                            end_byte,
                            first_row: u32::try_from(first.row).ok()?,
                            last_row: u32::try_from(last_row).ok()?,
                            header_rows: u32::try_from(
                                header_last.clamp(first.row, last_row) - first.row + 1,
                            )
                            .ok()?,
                        });
                        open.push((end_byte, ordinal));
                    } else {
                        out.names_skipped = true;
                    }
                }
            }
            Role::Ident => {
                let (at, name) = name_bytes(lang, src, start, node.end_byte())?;
                // A longer name is never a changed name: no record.
                if name.len() <= MAX_NAME_BYTES {
                    if out.idents.len() >= max_idents {
                        cut = true;
                    } else {
                        let (parent, parent_field) = path.last().copied().unwrap_or((0, 0));
                        let grand = path
                            .len()
                            .checked_sub(2)
                            .and_then(|i| path.get(i))
                            .map_or(0, |p| p.0);
                        let site = Site {
                            leaf: table.kind(kind),
                            field: table.field(field),
                            parent: table.kind(parent),
                            parent_field: table.field(parent_field),
                            grand: table.kind(grand),
                        };
                        let class = class_of(lang, &site);
                        let pos = pos_of(lang, &site);
                        out.idents.push(Ident {
                            hash: fnv1a(name),
                            start: u32::try_from(at).ok()?,
                            enclosing: open.last().map_or(NO_ENCLOSING, |&(_, o)| o),
                            len: u16::try_from(name.len()).ok()?,
                            class,
                            pos,
                        });
                    }
                }
            }
        }
        if cursor.goto_first_child() {
            path.push((kind, field));
            continue;
        }
        // The next node: a sibling, or the next sibling of an ancestor.
        while !cursor.goto_next_sibling() {
            if path.len() <= 1 || !cursor.goto_parent() {
                break 'walk;
            }
            path.pop();
        }
    }
    Some((out, cut))
}

/// The row of the colon before the body of a Python definition: the end of the
/// child that comes just before the body. A definition has a handful of
/// children, and this uses no parent or sibling call.
fn colon_row(def: &tree_sitter::Node, body: &tree_sitter::Node) -> usize {
    let mut before = body.start_position().row;
    for i in 0..def.child_count() {
        match def.child(i) {
            Some(c) if c.id() == body.id() => break,
            Some(c) => before = c.end_position().row,
            None => break,
        }
    }
    before
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::model::facts::walk_cap;
    use crate::parse::{Limits, Parsers, Verdict};

    const MIB: usize = 1024 * 1024;

    /// Parses `src` (it must be clean) and collects.
    fn run(
        lang: Language,
        src: &[u8],
        cap: u64,
        max_idents: usize,
    ) -> (Option<(Symbols, bool)>, u64) {
        let (v, _, r) = Parsers::new().parse_with(lang, src, Limits::DEFAULT, |t| {
            collect_counted(lang, t, src, cap, max_idents)
        });
        assert_eq!(v, Verdict::Clean, "{}", clip(src));
        r.expect("the closure ran")
    }

    fn clip(src: &[u8]) -> String {
        String::from_utf8_lossy(&src[..src.len().min(200)]).into_owned()
    }

    /// The symbols of `src` with every cap out of the way.
    fn symbols(lang: Language, src: &str) -> Symbols {
        let (got, _) = run(lang, src.as_bytes(), walk_cap(src.len()), usize::MAX);
        let (s, cut) = got.unwrap_or_else(|| panic!("no symbols: {src}"));
        assert!(!cut);
        s
    }

    fn text(src: &str, r: Range<usize>) -> &str {
        src.get(r).expect("in range")
    }

    fn name_of<'a>(src: &'a str, d: &Def) -> &'a str {
        text(src, d.name.start as usize..d.name.end as usize)
    }

    /// Each definition as its kind and name, in the order the walk finds them.
    fn defs<'a>(src: &'a str, s: &Symbols) -> Vec<(SymKind, &'a str)> {
        s.defs.iter().map(|d| (d.kind, name_of(src, d))).collect()
    }

    fn ident_text<'a>(src: &'a str, i: &Ident) -> &'a str {
        text(src, i.start as usize..i.start as usize + usize::from(i.len))
    }

    /// The classes of every identifier whose text is `name`.
    fn classes(lang: Language, src: &str, name: &str) -> Vec<Class> {
        let s = symbols(lang, src);
        s.idents
            .iter()
            .filter(|i| ident_text(src, i) == name)
            .map(|i| i.class)
            .collect()
    }

    /// The name of the definition around the first identifier called `name`.
    fn enclosing_of<'a>(src: &'a str, s: &Symbols, name: &str) -> Option<&'a str> {
        let i = s
            .idents
            .iter()
            .find(|i| ident_text(src, i) == name)
            .unwrap_or_else(|| panic!("no identifier {name}"));
        (i.enclosing != NO_ENCLOSING)
            .then(|| name_of(src, s.defs.get(i.enclosing as usize).expect("a def")))
    }

    const RUST_DEFS: &str = "\
fn free() {}
struct S;
enum E { A }
union U { a: u8 }
trait T { fn sig(&self); fn dflt(&self) {} }
type Al = u8;
const C: u8 = 1;
static ST: u8 = 1;
macro_rules! mm { () => {} }
mod with_body { fn inner() { fn nested() {} } }
mod no_body;
impl S { fn method(&self) {} }
impl T for S { fn m2(&self) {} }
fn r#match() {}
";

    const PY_DEFS: &str = "\
def top(): pass
class K:
    def method(self): pass
    class Inner: pass
@deco
def decorated(): pass
def outer():
    class InFn:
        pass
    def nested(): pass
async def coro(): pass
";

    /// R75's list, one line each: what is a definition and what is not. A trait
    /// method with no body, `mod m;` and an `impl` are not; a Python class in a
    /// function, a decorated function and an `async def` are.
    #[test]
    fn definitions_table() {
        use SymKind::{Class as Cl, Const, Enum, Function as F, Macro, Module, Static, Struct};
        use SymKind::{Trait, Type, Union};
        let rust = symbols(Language::Rust, RUST_DEFS);
        assert_eq!(
            defs(RUST_DEFS, &rust),
            [
                (F, "free"),
                (Struct, "S"),
                (Enum, "E"),
                (Union, "U"),
                (Trait, "T"),
                (F, "dflt"),
                (Type, "Al"),
                (Const, "C"),
                (Static, "ST"),
                (Macro, "mm"),
                (Module, "with_body"),
                (F, "inner"),
                (F, "nested"),
                (F, "method"),
                (F, "m2"),
                (F, "match"),
            ]
        );
        assert!(!rust.names_skipped);
        let py = symbols(Language::Python, PY_DEFS);
        assert_eq!(
            defs(PY_DEFS, &py),
            [
                (F, "top"),
                (Cl, "K"),
                (F, "method"),
                (Cl, "Inner"),
                (F, "decorated"),
                (F, "outer"),
                (Cl, "InFn"),
                (F, "nested"),
                (F, "coro"),
            ]
        );
        assert!(!py.names_skipped);
    }

    /// A definition's rows are its own lines, and `header_rows` ends at the line
    /// that holds the opening of the body. CRLF does not move a row.
    #[test]
    fn rows_and_header_rows() {
        let rs = "fn a(\n    x: u8,\n) -> u8 {\n    x\n}\nstruct S;\nstruct T {\n    a: u8,\n}\n";
        let s = symbols(Language::Rust, rs);
        let rows: Vec<_> = s
            .defs
            .iter()
            .map(|d| (name_of(rs, d), d.first_row, d.last_row, d.header_rows))
            .collect();
        assert_eq!(rows, [("a", 0, 4, 3), ("S", 5, 5, 1), ("T", 6, 8, 1)]);
        let py = "def a(\n    x,\n):\n    return x\nclass K: pass\n";
        let s = symbols(Language::Python, py);
        let rows: Vec<_> = s
            .defs
            .iter()
            .map(|d| (name_of(py, d), d.first_row, d.last_row, d.header_rows))
            .collect();
        assert_eq!(rows, [("a", 0, 3, 3), ("K", 4, 4, 1)]);
        let crlf = "fn a() {\r\n}\r\nfn b() {}\r\n";
        let s = symbols(Language::Rust, crlf);
        let rows: Vec<_> = s
            .defs
            .iter()
            .map(|d| (d.first_row, d.last_row, d.header_rows))
            .collect();
        assert_eq!(rows, [(0, 1, 1), (2, 2, 1)]);
    }

    /// A name is its exact bytes: the NFC and NFD spellings of one word are two
    /// names (R78).
    #[test]
    fn names_are_exact_bytes() {
        for lang in [Language::Rust, Language::Python] {
            let nfc = "caf\u{e9}";
            let nfd = "cafe\u{301}";
            let src = match lang {
                Language::Rust => format!("fn {nfc}() {{}}\nfn {nfd}() {{}}\n"),
                Language::Python => format!("def {nfc}(): pass\ndef {nfd}(): pass\n"),
            };
            let s = symbols(lang, &src);
            let names: Vec<_> = s.defs.iter().map(|d| name_of(&src, d)).collect();
            assert_eq!(names, [nfc, nfd], "{lang:?}");
            assert_ne!(names[0].as_bytes(), names[1].as_bytes());
            let hashes: Vec<_> = s.idents.iter().map(|i| i.hash).collect();
            assert_eq!(hashes.len(), 2, "{lang:?}");
            assert_ne!(hashes[0], hashes[1], "{lang:?}");
        }
    }

    /// `r#match` is the name `match`, in a definition and in a use, and its hash
    /// is the hash of the plain name.
    #[test]
    fn a_raw_identifier_loses_its_prefix() {
        let src = "fn r#match() { r#match(); r#async(); match_(); }\n";
        let s = symbols(Language::Rust, src);
        assert_eq!(defs(src, &s), [(SymKind::Function, "match")]);
        let names: Vec<_> = s.idents.iter().map(|i| ident_text(src, i)).collect();
        assert_eq!(names, ["match", "match", "async", "match_"]);
        assert_eq!(s.idents[0].hash, s.idents[1].hash);
        assert_ne!(s.idents[1].hash, s.idents[3].hash);
    }

    /// A name of 256 bytes is kept. One of 257 is not a definition and is not
    /// recorded, and the side says a name was skipped.
    #[test]
    fn a_name_over_256_bytes_is_skipped_and_flagged() {
        for lang in [Language::Rust, Language::Python] {
            let def = |name: &str| match lang {
                Language::Rust => format!("fn {name}() {{}}\nfn ok() {{}}\n"),
                Language::Python => format!("def {name}(): pass\ndef ok(): pass\n"),
            };
            let at = "a".repeat(MAX_NAME_BYTES);
            let src = def(&at);
            let s = symbols(lang, &src);
            assert_eq!(
                defs(&src, &s),
                [(SymKind::Function, &at[..]), (SymKind::Function, "ok")]
            );
            assert!(!s.names_skipped, "{lang:?}");
            assert_eq!(s.idents.len(), 2, "{lang:?}");
            let over = "a".repeat(MAX_NAME_BYTES + 1);
            let src = def(&over);
            let s = symbols(lang, &src);
            assert_eq!(defs(&src, &s), [(SymKind::Function, "ok")], "{lang:?}");
            assert!(s.names_skipped, "{lang:?}");
            assert_eq!(s.idents.len(), 1, "no record for a name over the cap");
            // A multi-byte name is measured in bytes.
            let wide = "\u{e9}".repeat(MAX_NAME_BYTES / 2 + 1);
            let s = symbols(lang, &def(&wide));
            assert!(s.names_skipped, "{lang:?}: {} bytes", wide.len());
        }
    }

    /// A 1 MiB identifier is parsed, gives no definition and no record, and the
    /// walk stays linear.
    #[test]
    fn a_1_mib_identifier_gives_no_definition_and_no_record() {
        for lang in [Language::Rust, Language::Python] {
            let name = "a".repeat(MIB - 64);
            let src = match lang {
                Language::Rust => format!("fn {name}() {{}}\n"),
                Language::Python => format!("def {name}(): pass\n"),
            };
            let (got, nodes) = run(lang, src.as_bytes(), walk_cap(src.len()), usize::MAX);
            let (s, _) = got.expect("symbols");
            assert!(s.defs.is_empty(), "{lang:?}");
            assert!(s.idents.is_empty(), "{lang:?}");
            assert!(s.names_skipped, "{lang:?}");
            assert!(nodes < 100, "{lang:?}: {nodes}");
        }
    }

    /// Control characters in a string or a comment are not names and break
    /// nothing. Bytes that are not UTF-8 never reach the walk: the parser refuses
    /// them first.
    #[test]
    fn control_characters_are_text_and_non_utf8_never_reaches_the_walk() {
        let src = "fn f() { let _ = \"a\u{1}\u{7f}b\"; g(); } // \u{7}\u{1b}[0m\n";
        let s = symbols(Language::Rust, src);
        assert_eq!(defs(src, &s), [(SymKind::Function, "f")]);
        let names: Vec<_> = s.idents.iter().map(|i| ident_text(src, i)).collect();
        assert_eq!(names, ["f", "g"]);
        let bad = b"fn f() {}\n// \xff\xfe\n";
        let (v, _, r) = Parsers::new().parse_with(Language::Rust, bad, Limits::DEFAULT, |t| {
            collect(Language::Rust, t, bad, walk_cap(bad.len()), usize::MAX)
        });
        assert_ne!(v, Verdict::Clean);
        assert!(r.is_none(), "the closure did not run");
    }

    /// The enclosing definition is the innermost one that is still open. An
    /// identifier that starts where a definition ends is outside it (`end <=
    /// start` pops), and one outside every definition has none.
    #[test]
    fn enclosing_is_the_innermost_open_definition() {
        let rs = "use x::y;\nfn a(){fn b(){inb();}f();}\nstruct S;\nconst C: u8 = g();\nfn d() { h(); }\n";
        let s = symbols(Language::Rust, rs);
        for (name, want) in [
            ("x", None),
            ("inb", Some("b")),
            ("f", Some("a")),
            ("g", Some("C")),
            ("h", Some("d")),
        ] {
            assert_eq!(enclosing_of(rs, &s, name), want, "{name}");
        }
        let py = "def a():\n    def b():\n        inb()\n    f()\nclass K:\n    def m(self):\n        g()\nh()\n";
        let s = symbols(Language::Python, py);
        for (name, want) in [
            ("inb", Some("b")),
            ("f", Some("a")),
            ("g", Some("m")),
            ("h", None),
        ] {
            assert_eq!(enclosing_of(py, &s, name), want, "{name}");
        }
    }

    /// A side with a clean parse and more than 100,000 definitions has no symbols.
    #[test]
    fn more_than_100000_definitions_give_no_symbols() {
        let at = "fn a(){}\n".repeat(MAX_DEFS_PER_FILE);
        let (got, _) = run(
            Language::Rust,
            at.as_bytes(),
            walk_cap(at.len()),
            usize::MAX,
        );
        assert_eq!(got.expect("at the cap").0.defs.len(), MAX_DEFS_PER_FILE);
        let over = "fn a(){}\n".repeat(MAX_DEFS_PER_FILE + 1);
        let (got, _) = run(
            Language::Rust,
            over.as_bytes(),
            walk_cap(over.len()),
            usize::MAX,
        );
        assert_eq!(got, None);
    }

    /// A walk that would pass the cap gives no symbols, and the count never
    /// passes the cap. With the cap at the exact count the walk completes.
    #[test]
    fn a_side_over_the_walk_cap_has_no_symbols() {
        for (lang, src) in [
            (Language::Rust, "fn f() { let x = 1 + 2; }\nstruct S;\n"),
            (
                Language::Python,
                "def f():\n    return 1 + 2\n\nclass S:\n    pass\n",
            ),
        ] {
            let go = |cap: u64| run(lang, src.as_bytes(), cap, usize::MAX);
            let (full, n) = go(1_000_000);
            assert!(full.is_some() && n >= 3, "{lang:?} {n}");
            let (exact, n_exact) = go(n);
            assert_eq!(exact, full, "{lang:?}");
            assert_eq!(n_exact, n);
            let (short, n_short) = go(n - 1);
            assert_eq!(short, None, "{lang:?}");
            assert_eq!(n_short, n - 1, "the count stops at the cap");
            assert_eq!(go(0), (None, 0), "{lang:?}");
        }
    }

    /// An index of 1,000 records of a 1 MiB file: the first 1,000 identifiers in
    /// walk order are kept, the definitions are not cut, and the cut is reported.
    /// One record fewer than the count is a cut; the exact count is not.
    #[test]
    fn the_index_stops_at_the_record_cap() {
        let big = format!("fn g() {{{}}}\n", "f();".repeat(250_000));
        assert!(big.len() <= MIB);
        let (got, _) = run(Language::Rust, big.as_bytes(), walk_cap(big.len()), 1000);
        let (s, cut) = got.expect("symbols");
        assert_eq!(s.idents.len(), 1000);
        assert!(cut);
        assert_eq!(s.defs.len(), 1, "the definitions are still found");
        assert_eq!(ident_text(&big, &s.idents[0]), "g");
        let small = "fn g() { f(); f(); }\n";
        let go = |max: usize| {
            let (got, _) = run(Language::Rust, small.as_bytes(), walk_cap(small.len()), max);
            let (s, cut) = got.expect("symbols");
            (s.idents.len(), s.defs.len(), cut)
        };
        assert_eq!(go(3), (3, 1, false));
        assert_eq!(go(2), (2, 1, true));
        assert_eq!(go(0), (0, 1, true));
    }

    /// Each class of R78 in each language, one case per rule, on real source. The
    /// name is `tgt`, and every identifier of that name in the case has the class.
    /// A misspelled kind or field name in the table would fail its row.
    #[test]
    fn class_table_rust_and_python() {
        use Class::{Member, NoEdge, Other, Path};
        let rust: &[(&str, &str, Class)] = &[
            ("def name", "fn tgt() {}", NoEdge),
            ("struct name", "struct tgt;", NoEdge),
            ("enum variant", "enum E { tgt }", NoEdge),
            ("mod name", "mod tgt {}", NoEdge),
            ("const name", "const tgt: u8 = 1;", NoEdge),
            ("field decl", "struct S { tgt: u8 }", NoEdge),
            ("field read", "fn f(x: S) { let _ = x.tgt; }", NoEdge),
            ("field write", "fn f(x: S) { x.tgt = 1; }", NoEdge),
            ("field init", "fn f() { let _ = S { tgt: 1 }; }", NoEdge),
            (
                "shorthand init",
                "fn f(tgt: u8) { let _ = S { tgt }; }",
                NoEdge,
            ),
            ("field pattern", "fn f(s: S) { let S { tgt } = s; }", NoEdge),
            ("let binding", "fn f() { let tgt = 1; }", NoEdge),
            ("parameter", "fn f(tgt: u8) {}", NoEdge),
            ("closure param", "fn f() { let _ = |tgt| 1; }", NoEdge),
            (
                "match binding",
                "fn f(x: u8) { match x { tgt => {} } }",
                NoEdge,
            ),
            ("for binding", "fn f(x: V) { for tgt in x {} }", NoEdge),
            ("lifetime", "fn f<'tgt>(x: &'tgt u8) {}", NoEdge),
            ("label", "fn f() { 'tgt: loop { break 'tgt; } }", NoEdge),
            ("generic param", "fn f<tgt>() {}", NoEdge),
            ("use alias", "use a::b as tgt;", NoEdge),
            ("method call", "fn f(x: S) { x.tgt(); }", Member),
            ("turbofish method", "fn f(x: S) { x.tgt::<u8>(); }", Member),
            ("chained method", "fn f(x: S) { x.a().tgt(); }", Member),
            ("free call", "fn f() { tgt(); }", Path),
            ("path call, first", "fn f() { tgt::new(); }", Path),
            ("path call, last", "fn f() { S::tgt(); }", Path),
            ("generic call", "fn f() { tgt::<u8>(); }", Path),
            ("type position", "fn f(x: tgt) {}", Path),
            ("type argument", "fn f(x: Vec<tgt>) {}", Path),
            ("trait bound", "fn f<T: tgt>() {}", Path),
            ("use, last", "use a::tgt;", Path),
            ("use, first", "use tgt::a;", Path),
            ("use list", "use a::{tgt, b};", Path),
            ("impl target", "impl tgt {}", Path),
            ("impl for", "impl Tr for tgt {}", Path),
            ("macro call", "fn f() { tgt!(); }", Path),
            ("attribute", "#[tgt] fn f() {}", Path),
            ("struct literal", "fn f() { let _ = tgt { a: 1 }; }", Path),
            (
                "tuple struct pattern",
                "fn f(x: u8) { match x { tgt(a) => {} } }",
                Path,
            ),
            ("macro token tree", "fn f() { m!(tgt); }", Other),
            ("derive token tree", "#[derive(tgt)] struct S;", Other),
            ("value use", "fn f() { let _ = tgt; }", Other),
            ("argument", "fn f() { g(tgt); }", Other),
            ("field base", "fn f() { let _ = tgt.a; }", Other),
            ("operand", "fn f() { let _ = tgt + 1; }", Other),
        ];
        let python: &[(&str, &str, Class)] = &[
            ("def name", "def tgt(): pass", NoEdge),
            ("class name", "class tgt: pass", NoEdge),
            ("parameter", "def f(tgt): pass", NoEdge),
            ("typed parameter", "def f(tgt: int): pass", NoEdge),
            ("default parameter", "def f(tgt=1): pass", NoEdge),
            ("splat parameter", "def f(*tgt): pass", NoEdge),
            ("lambda parameter", "x = lambda tgt: 1", NoEdge),
            ("keyword argument", "f(tgt=1)", NoEdge),
            ("module binding", "tgt = 1", NoEdge),
            ("local binding", "def f():\n    tgt = 1", NoEdge),
            ("augmented binding", "tgt += 1", NoEdge),
            ("tuple binding", "a, tgt = x", NoEdge),
            ("for binding", "for tgt in x: pass", NoEdge),
            ("comprehension binding", "y = [1 for tgt in x]", NoEdge),
            ("with alias", "with a as tgt: pass", NoEdge),
            ("except alias", "try: pass\nexcept E as tgt: pass", NoEdge),
            ("import alias", "import a as tgt", NoEdge),
            ("global", "def f():\n    global tgt", NoEdge),
            ("walrus", "y = (tgt := 1)", NoEdge),
            ("attribute read", "y = a.tgt", NoEdge),
            ("attribute write", "a.tgt = 1", NoEdge),
            ("method call", "a.tgt()", Member),
            ("chained method call", "a.b.tgt(1)", Member),
            ("free call", "tgt()", Path),
            ("annotation", "def f(x: tgt): pass", Path),
            ("return annotation", "def f() -> tgt: pass", Path),
            ("variable annotation", "x: tgt = 1", Path),
            ("decorator", "@tgt\ndef f(): pass", Path),
            ("decorator call", "@tgt(1)\ndef f(): pass", Path),
            ("decorator attribute", "@a.tgt\ndef f(): pass", Path),
            ("import", "import tgt", Path),
            ("import from, module", "from tgt import a", Path),
            ("import from, name", "from a import tgt", Path),
            ("import dotted", "import a.tgt", Path),
            ("base class", "class C(tgt): pass", Path),
            ("value use", "x = tgt", Other),
            ("argument", "f(tgt)", Other),
            ("keyword value", "f(a=tgt)", Other),
            ("attribute base", "y = tgt.a", Other),
            ("return value", "def f():\n    return tgt", Other),
            ("operand", "y = tgt + 1", Other),
        ];
        for (lang, table) in [(Language::Rust, rust), (Language::Python, python)] {
            for &(what, src, want) in table {
                let src = format!("{src}\n");
                let got = classes(lang, &src, "tgt");
                assert!(!got.is_empty(), "{lang:?} {what}: no identifier in {src}");
                assert!(
                    got.iter().all(|&c| c == want),
                    "{lang:?} {what}: {got:?}, want {want:?}, in {src}"
                );
            }
        }
    }

    /// The position of each use, by real source (R78): which kinds of definition
    /// the use can name. The name is `tgt`, and every identifier of that name in
    /// the case has the position.
    #[test]
    fn pos_table_rust_and_python() {
        use Pos::{Call, Macro, Mention, Type};
        let rust: &[(&str, &str, Pos)] = &[
            ("free call", "fn f() { tgt(); }", Call),
            ("generic call", "fn f() { tgt::<u8>(); }", Call),
            ("macro call", "fn f() { tgt!(); }", Macro),
            ("path call, last", "fn f() { S::tgt(); }", Mention),
            ("path call, first", "fn f() { tgt::new(); }", Mention),
            ("method call", "fn f(x: S) { x.tgt(); }", Mention),
            ("type position", "fn f(x: tgt) {}", Type),
            ("type argument", "fn f(x: Vec<tgt>) {}", Type),
            ("impl target", "impl tgt {}", Type),
            ("struct literal", "fn f() { let _ = tgt { a: 1 }; }", Type),
            ("use", "use a::tgt;", Mention),
            ("attribute", "#[tgt] fn f() {}", Mention),
            ("value use", "fn f() { let _ = tgt; }", Mention),
            ("argument", "fn f() { g(tgt); }", Mention),
            ("macro token tree", "fn f() { m!(tgt); }", Mention),
        ];
        let python: &[(&str, &str, Pos)] = &[
            ("free call", "tgt()", Call),
            ("decorator", "@tgt\ndef f(): pass", Call),
            ("decorator call", "@tgt(1)\ndef f(): pass", Call),
            ("method call", "a.tgt()", Mention),
            ("annotation", "def f(x: tgt): pass", Type),
            ("return annotation", "def f() -> tgt: pass", Type),
            ("variable annotation", "x: tgt = 1", Type),
            ("generic annotation", "def f(x: tgt[int]): pass", Type),
            ("base class", "class C(tgt): pass", Type),
            ("import", "import tgt", Mention),
            ("import from", "from a import tgt", Mention),
            ("value use", "x = tgt", Mention),
            ("argument", "f(tgt)", Mention),
        ];
        for (lang, table) in [(Language::Rust, rust), (Language::Python, python)] {
            for &(what, src, want) in table {
                let src = format!("{src}\n");
                let s = symbols(lang, &src);
                let got: Vec<Pos> = s
                    .idents
                    .iter()
                    .filter(|i| ident_text(&src, i) == "tgt")
                    .map(|i| i.pos)
                    .collect();
                assert!(!got.is_empty(), "{lang:?} {what}: no identifier in {src}");
                assert!(
                    got.iter().all(|&p| p == want),
                    "{lang:?} {what}: {got:?}, want {want:?}, in {src}"
                );
            }
        }
    }

    /// Which kinds of definition each position fits (R78): a call names a
    /// function or a class, a type position a type, and a mention any kind.
    #[test]
    fn a_position_fits_the_kinds_it_can_name() {
        use SymKind::*;
        let all = [
            Function, Struct, Enum, Union, Trait, Type, Const, Static, Macro, Module, Class,
        ];
        let fits = |p: Pos| -> Vec<SymKind> { all.into_iter().filter(|&k| p.fits(k)).collect() };
        assert_eq!(fits(Pos::Call), [Function, Class]);
        assert_eq!(fits(Pos::Type), [Struct, Enum, Union, Trait, Type, Class]);
        assert_eq!(fits(Pos::Macro), [Macro]);
        assert_eq!(fits(Pos::Mention), all);
    }

    /// Every kind name and field name the class table uses is in the grammar the
    /// crate pins (tree-sitter-rust 0.24.2, tree-sitter-python 0.25.0).
    #[test]
    fn the_class_table_names_exist_in_the_grammars() {
        for (lang, ts) in [
            (
                Language::Rust,
                tree_sitter::Language::new(tree_sitter_rust::LANGUAGE),
            ),
            (
                Language::Python,
                tree_sitter::Language::new(tree_sitter_python::LANGUAGE),
            ),
        ] {
            let (kinds, fields) = table_names(lang);
            assert!(!kinds.is_empty() && !fields.is_empty(), "{lang:?}");
            for k in kinds {
                assert_ne!(ts.id_for_node_kind(k, true), 0, "{lang:?}: no kind {k}");
            }
            for f in fields {
                assert!(ts.field_id_for_name(f).is_some(), "{lang:?}: no field {f}");
            }
        }
    }

    /// Runs the closure on a worker with a time limit.
    fn within<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
        // Measured on a debug build, M1 Max: under 5 s for each case. The limit
        // is 12 times that, to catch a quadratic walk (30,000 nested modules and
        // 30,000 uses is 900 million steps with a parent climb) and not a busy
        // machine.
        review_testkit::with_timeout(Duration::from_secs(60), what, f)
    }

    /// `(what, language, source, definitions, `f` identifiers, kind of the
    /// definition around each `f`)`.
    type Deep = (
        &'static str,
        Language,
        String,
        usize,
        usize,
        Option<SymKind>,
    );

    /// Deep nesting followed by many flat uses is linear: the node count is at
    /// most `walk_cap`, the stack of open definitions is popped as it goes, and
    /// the call returns inside a time limit. A walk that climbed with `parent`
    /// for each use would take hundreds of millions of steps.
    #[test]
    fn the_walk_is_linear_on_deep_nesting() {
        let rust_mods = format!(
            "{}{}{}",
            "mod a {".repeat(30_000),
            "}".repeat(30_000),
            "const C: u8 = f();\n".repeat(30_000)
        );
        let py_classes = {
            let mut s = String::new();
            for i in 0..500 {
                s.push_str(&" ".repeat(i));
                s.push_str("class A:\n");
            }
            s.push_str(&" ".repeat(500));
            s.push_str("pass\n");
            s.push_str(&"f()\n".repeat(200_000));
            s
        };
        let rust_calls = format!(
            "const C: u8 = {}{};\n",
            "f(".repeat(20_000),
            ")".repeat(20_000)
        );
        let py_calls = format!("{}{}\n", "f(".repeat(20_000), ")".repeat(20_000));
        let cases: Vec<Deep> = vec![
            (
                "rs mods",
                Language::Rust,
                rust_mods,
                60_000,
                30_000,
                Some(SymKind::Const),
            ),
            (
                "py classes",
                Language::Python,
                py_classes,
                500,
                200_000,
                None,
            ),
            (
                "rs f(f(",
                Language::Rust,
                rust_calls,
                1,
                20_000,
                Some(SymKind::Const),
            ),
            ("py f(f(", Language::Python, py_calls, 0, 20_000, None),
        ];
        for (what, lang, src, n_defs, n_f, around) in cases {
            assert!(src.len() <= MIB, "{what}: {}", src.len());
            let len = src.len();
            let (found, defs, nodes) = within(what, move || {
                let (got, nodes) = run(lang, src.as_bytes(), walk_cap(len), usize::MAX);
                let (s, cut) = got.expect("symbols");
                assert!(!cut);
                // `f` is the one name of one byte that is not `C`, `a` or `A`.
                let found: Vec<_> = s
                    .idents
                    .iter()
                    .filter(|i| i.len == 1 && src.as_bytes()[i.start as usize] == b'f')
                    .map(|i| {
                        (i.enclosing != NO_ENCLOSING).then(|| s.defs[i.enclosing as usize].kind)
                    })
                    .collect();
                (found, s.defs.len(), nodes)
            });
            assert!(nodes <= walk_cap(len), "{what}: {nodes} nodes");
            assert_eq!(defs, n_defs, "{what}");
            assert_eq!(found.len(), n_f, "{what}");
            assert!(found.iter().all(|k| *k == around), "{what}");
        }
    }

    /// 250,000 identifiers in one 1 MiB file with no record cap: every one gets
    /// a record, the walk stays under `walk_cap`, and each is inside the one
    /// function. Python the same with a call for each line.
    #[test]
    fn a_flood_of_identifiers_is_indexed_in_one_pass() {
        let rs = format!("fn g() {{{}}}\n", "f();".repeat(250_000));
        let py = format!("def g():\n{}", " f()\n".repeat(200_000));
        for (lang, src, want) in [
            (Language::Rust, rs, 250_001),
            (Language::Python, py, 200_001),
        ] {
            assert!(src.len() <= MIB);
            let len = src.len();
            let (n, outside, nodes) = within("flood", move || {
                let (got, nodes) = run(lang, src.as_bytes(), walk_cap(len), usize::MAX);
                let (s, cut) = got.expect("symbols");
                assert!(!cut);
                let outside = s.idents.iter().filter(|i| i.enclosing != 0).count();
                (s.idents.len(), outside, nodes)
            });
            assert_eq!(n, want, "{lang:?}: g and each f");
            assert_eq!(outside, 0, "{lang:?}");
            assert!(nodes <= walk_cap(len), "{lang:?}: {nodes}");
        }
    }

    /// The text of each test range of a clean Rust source.
    fn test_texts(src: &str) -> Vec<&str> {
        symbols(Language::Rust, src)
            .test_ranges
            .iter()
            .map(|&(a, b)| text(src, a as usize..b as usize))
            .collect()
    }

    #[test]
    fn test_ranges_table() {
        let table: &[(&str, &str, &[&str])] = &[
            (
                "a cfg(test) module",
                "fn f() {}\n#[cfg(test)]\nmod tests { fn a() {} }\nfn g() {}\n",
                &["#[cfg(test)]\nmod tests { fn a() {} }"],
            ),
            (
                "a test function",
                "#[test]\nfn t() {}\nfn other() {}\n",
                &["#[test]\nfn t() {}"],
            ),
            (
                "two modules",
                "#[cfg(test)]\nmod a { fn x() {} }\nfn mid() {}\n#[cfg(test)]\nmod b {}\n",
                &[
                    "#[cfg(test)]\nmod a { fn x() {} }",
                    "#[cfg(test)]\nmod b {}",
                ],
            ),
            (
                "an impl method",
                "impl S {\n    #[test]\n    fn t() {}\n    fn u() {}\n}\n",
                &["#[test]\n    fn t() {}"],
            ),
            (
                "a test module that is a file",
                "#[cfg(test)]\nmod tests;\n",
                &["#[cfg(test)]\nmod tests;"],
            ),
            (
                "attributes and comments between the attribute and the item",
                "#[cfg(test)]\n#[allow(dead_code)]\n// note\n/* more */\nmod t {}\nfn after() {}\n",
                &["#[cfg(test)]\n#[allow(dead_code)]\n// note\n/* more */\nmod t {}"],
            ),
            (
                "both attributes name one item",
                "#[cfg(test)]\n#[test]\nfn t() {}\n",
                &["#[cfg(test)]\n#[test]\nfn t() {}"],
            ),
            (
                "a test in a test module is inside the outer range",
                "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a() {}\n    #[test]\n    fn b() {}\n}\n",
                &[
                    "#[cfg(test)]\nmod tests {\n    #[test]\n    fn a() {}\n    #[test]\n    fn b() {}\n}",
                ],
            ),
            (
                "a test module inside code is a range",
                "mod outer {\n    #[cfg(test)]\n    mod t {}\n    fn code() {}\n}\n",
                &["#[cfg(test)]\n    mod t {}"],
            ),
            (
                "crlf",
                "#[test]\r\nfn t() {}\r\nfn u() {}\r\n",
                &["#[test]\r\nfn t() {}"],
            ),
            // The range starts at the test attribute, not at an attribute before it.
            (
                "another attribute before the test one",
                "#[ignore]\n#[test]\nfn t() {}\n",
                &["#[test]\nfn t() {}"],
            ),
            // Only the two spellings of R84 count.
            ("cfg(not(test))", "#[cfg(not(test))]\nmod m {}\n", &[]),
            ("cfg(all(test))", "#[cfg(all(test, unix))]\nmod m {}\n", &[]),
            (
                "cfg_attr",
                "#[cfg_attr(test, derive(Debug))]\nstruct S;\n",
                &[],
            ),
            ("spaced", "#[ test ]\nfn t() {}\n", &[]),
            ("tokio test", "#[tokio::test]\nasync fn t() {}\n", &[]),
            ("inner attribute", "#![cfg(test)]\nfn t() {}\n", &[]),
            ("derive", "#[derive(Debug)]\nstruct S;\n", &[]),
            // Text that only looks like an attribute: no `attribute_item` node.
            ("line comment", "// #[cfg(test)]\nmod m {}\n", &[]),
            ("doc comment", "/// #[test]\nfn f() {}\n", &[]),
            ("block comment", "/* #[cfg(test)] */ mod m {}\n", &[]),
            (
                "string",
                "const S: &str = \"#[cfg(test)]\";\nfn f() {}\n",
                &[],
            ),
            (
                "raw string",
                "const S: &str = r#\"\n#[test]\n\"#;\nfn f() {}\n",
                &[],
            ),
            (
                "a macro body",
                "macro_rules! m { () => { #[test] fn x() {} } }\nfn f() {}\n",
                &[],
            ),
        ];
        for (what, src, want) in table {
            assert_eq!(test_texts(src), *want, "{what}");
            assert!(!symbols(Language::Rust, src).test_ranges_cut, "{what}");
        }
    }

    #[test]
    fn test_ranges_stop_at_1024() {
        let src: String = (0..2_000)
            .map(|i| format!("#[test]\nfn t{i}() {{}}\n"))
            .collect();
        let got = test_texts(&src);
        assert_eq!(got.len(), MAX_TEST_RANGES);
        assert!(symbols(Language::Rust, &src).test_ranges_cut);
        assert_eq!(got[0], "#[test]\nfn t0() {}");
        assert_eq!(
            got[MAX_TEST_RANGES - 1],
            format!("#[test]\nfn t{}() {{}}", MAX_TEST_RANGES - 1)
        );
        // Exactly at the bound.
        let at: String = (0..MAX_TEST_RANGES)
            .map(|i| format!("#[test]\nfn t{i}() {{}}\n"))
            .collect();
        assert_eq!(test_texts(&at).len(), MAX_TEST_RANGES);
        assert!(!symbols(Language::Rust, &at).test_ranges_cut);
        // One more item is a cut.
        let one_more = format!("{at}#[test]\nfn last() {{}}\n");
        assert_eq!(test_texts(&one_more).len(), MAX_TEST_RANGES);
        assert!(symbols(Language::Rust, &one_more).test_ranges_cut);
        // The ranges are sorted and disjoint, and the walk stays inside its cap.
        let s = symbols(Language::Rust, &src);
        assert!(s.test_ranges.windows(2).all(|w| w[0].1 <= w[1].0));
        // 2,000 definitions are all still found: the cut is on ranges only.
        assert_eq!(s.defs.len(), 2_000);
    }

    #[test]
    fn a_range_starts_at_the_test_attribute() {
        // A hunk on the attribute line is test code (R84), so the range starts
        // at the attribute and not at the item after it.
        for (src, attr) in [
            ("fn f() {}\n#[cfg(test)]\nmod t {}\n", "#[cfg(test)]"),
            ("fn f() {}\n    #[test]\n    fn t() {}\n", "#[test]"),
        ] {
            let s = symbols(Language::Rust, src);
            assert_eq!(s.test_ranges.len(), 1, "{src:?}");
            assert_eq!(s.test_ranges[0].0 as usize, src.find(attr).expect("attr"));
            assert_eq!(s.test_ranges[0].1 as usize, src.trim_end().len());
        }
    }

    #[test]
    fn python_has_no_test_ranges() {
        let src = "#[test]\n# #[cfg(test)]\ndef test_a():\n    pass\n\nclass TestB:\n    def test_c(self):\n        pass\n";
        assert!(symbols(Language::Python, src).test_ranges.is_empty());
        assert!(!symbols(Language::Python, src).test_ranges_cut);
    }

    #[test]
    fn nested_test_modules_give_one_range() {
        // 5,000 test modules inside each other: one range, and the walk is one
        // pass that never recurses.
        let deep = format!(
            "{}{}",
            "#[cfg(test)]\nmod a {".repeat(5_000),
            "}".repeat(5_000)
        );
        within("nested test modules", move || {
            let (got, nodes) = run(
                Language::Rust,
                deep.as_bytes(),
                walk_cap(deep.len()),
                usize::MAX,
            );
            let (s, _) = got.expect("symbols");
            assert!(nodes <= walk_cap(deep.len()));
            // Every inner module is inside the first range.
            assert_eq!(s.test_ranges.len(), 1);
            // Inner modules are inside the first range: they are no more items.
            assert!(!s.test_ranges_cut);
            assert_eq!(
                s.test_ranges[0].0 as usize,
                deep.find("#[cfg(test)]").expect("an attribute")
            );
        });
    }

    /// `symbols.rs` never asks a node for its parent or a sibling: those climb
    /// from the root, so a deep tree makes a walk quadratic. The needles are
    /// built here so this file does not contain them.
    #[test]
    fn no_parent_calls() {
        let src = include_str!("symbols.rs");
        for needle in [
            concat!(".par", "ent("),
            concat!(".prev_", "sibling("),
            concat!(".next_", "sibling("),
            concat!(".prev_named_", "sibling("),
            concat!(".next_named_", "sibling("),
        ] {
            assert!(!src.contains(needle), "symbols.rs calls {needle}");
        }
    }

    #[test]
    fn an_ident_record_is_16_bytes() {
        assert_eq!(std::mem::size_of::<Ident>(), 16);
    }
}
