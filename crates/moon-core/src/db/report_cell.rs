//! SQLite storage-class adapter shared by the report readers.

use moon_report_model::report::row::Cell;
use rusqlite::types::Value;

/// Move a SQLite cell into its storage-class equivalent in the report model.
pub(crate) fn report_cell(value: Value) -> Cell {
    match value {
        Value::Null => Cell::Null,
        Value::Integer(value) => Cell::Int(value),
        Value::Real(value) => Cell::Real(value),
        Value::Text(value) => Cell::Text(value),
        Value::Blob(value) => Cell::Blob(value),
    }
}
