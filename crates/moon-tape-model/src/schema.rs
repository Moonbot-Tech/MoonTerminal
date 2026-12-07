//! Strategy field metadata used to interpret tape-model inputs.

/// Schema-field widget kind from moonproto `StrategyFieldUiKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaFieldUi {
    Edit,
    Checkbox,
    Combo,
    Color,
}

/// Description of one strategy-schema field, decoupled from moonproto.
#[derive(Debug, Clone)]
pub struct SchemaField {
    pub name: String,
    /// Type name from the core schema, such as `Bool`, `Int32`, `Double`, or `String`. The UI uses
    /// it to avoid rendering numeric fields as multiline memos (see `is_memo_field`) and to decide
    /// whether typed text is a value this field can hold at all (see
    /// `field_text_is_valid`).
    pub type_name: String,
    pub ui: SchemaFieldUi,
    /// Static value list used to populate the field's Combo editor.
    pub picklist: Vec<String>,
    /// Formatted default value when the schema provides one.
    pub default: Option<String>,
}

/// Field section for one strategy kind, such as main or filters.
#[derive(Debug, Clone)]
pub struct SchemaSection {
    pub title: String,
    pub fields: Vec<SchemaField>,
}
