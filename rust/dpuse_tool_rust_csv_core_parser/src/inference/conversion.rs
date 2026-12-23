//! Reads a value as its column's audited type, as `conversion.ts` does for a load.

use super::classification::{is_definite_null_value, is_void_value, read_boolean_value};
use super::numeric::{NumericValue, UnitsId, convert_numeric_value, read_numeric_units};
use super::temporal::infer_temporal_value;
use super::{DataTypeId, DateOrderId, DecimalSeparatorId, trim};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

/// How a column's values are read, from its audit and the user's choices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnConversion {
    pub blank_values_are_empty: bool, // For a text column: whether blank values, such as '""' or only spaces, load as no value.
    pub data_type_id: DataTypeId,
    pub date_order_id: Option<DateOrderId>,
    pub decimal_separator_id: Option<DecimalSeparatorId>,
    pub is_whole_number_column: bool, // The column's subtype is 'integer' or 'bigint'.
    pub null_words_are_empty: bool,   // For a text column: whether null words such as 'NA' load as no value.
}

/// A value as a store holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StoreValue<'a> {
    BigInt(i64), // A whole number too large to be exact as a float.
    Boolean(bool),
    Number(f64),
    Text(&'a str),     // As written, spaces around it included.
    Milliseconds(f64), // A date, a time or both, since 1970 in UTC.
}

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

/// Reads a value as its column's audited type, with no guessing, and with the column's date order and decimal
/// separator. A void value, or one that does not fit the type, becomes None. Text is kept as written, blank values and
/// null words included, because in a text column both can be data.
pub fn convert_value<'a>(value: Option<&'a str>, column: &ColumnConversion) -> Option<StoreValue<'a>> {
    let value = value?;
    let trimmed_value = trim(value);
    if column.data_type_id == DataTypeId::String {
        return if is_text_value_empty(trimmed_value, column) { None } else { Some(StoreValue::Text(value)) };
    }
    if is_void_value(trimmed_value) {
        return None;
    }

    match column.data_type_id {
        DataTypeId::Boolean => read_boolean_value(trimmed_value).map(StoreValue::Boolean),
        DataTypeId::Numeric => convert_numeric_value(trimmed_value, column.decimal_separator_id, column.is_whole_number_column).map(|numeric_value| match numeric_value {
            NumericValue::BigInt(integer_value) => StoreValue::BigInt(integer_value),
            NumericValue::Number(number) => StoreValue::Number(number),
        }),
        DataTypeId::Temporal => infer_temporal_value(trimmed_value, column.date_order_id).map(|temporal_result| StoreValue::Milliseconds(temporal_result.milliseconds)),
        DataTypeId::String | DataTypeId::Unknown => None,
    }
}

/// The unit of a number: its currency, such as 'USD' or '€', or '%'. A number with no unit has none, and nor does a
/// value that is not a number. Most values in a wide file are empty or plain numbers, so they are turned away before
/// the number is read.
pub fn derive_unit(source_value: Option<&str>) -> Option<&'static str> {
    let source_value = source_value?;
    if has_no_unit_character(source_value) {
        return None;
    }
    let trimmed_value = trim(source_value);
    if trimmed_value.is_empty() {
        return None;
    }
    let (currency_symbol_id, units_id) = read_numeric_units(trimmed_value)?;
    if units_id == UnitsId::Percentage { Some("%") } else { currency_symbol_id }
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// In a text column, a word such as 'NULL' is always no value. A blank value, such as '""' or only spaces, and a word such
// as 'NA' are text, unless the user chose to read them as no value, because both can be data.
fn is_text_value_empty(trimmed_value: &str, column: &ColumnConversion) -> bool {
    if trimmed_value.is_empty() { column.blank_values_are_empty } else { is_definite_null_value(trimmed_value) || (column.null_words_are_empty && is_void_value(trimmed_value)) }
}

// Only digits, signs, separators and spaces, so the value holds no currency and no percent sign, whether or not it is a
// number. An exponent's 'e' is left out, because a currency can be written with that letter.
fn has_no_unit_character(value: &str) -> bool {
    value.bytes().all(|byte| byte.is_ascii_digit() || byte == b' ' || (b'+'..=b'.').contains(&byte))
}
