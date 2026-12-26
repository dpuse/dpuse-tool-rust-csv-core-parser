//! What one value is, for counting across its column, as `classification.ts` says it. A value is tried as nothing, a
//! boolean, a number, a date or time, and is otherwise text.

use super::numeric::{NumericMeasure, UnitsId, classify_numeric_value};
use super::temporal::{DateOrderEvidence, TemporalResult, describe_temporal_format, determine_date_order_evidence, infer_temporal_value, read_compact_temporal_value};
use super::{CharacterClass, DateOrderId, DecimalSeparatorId, FormatId, TypeKey, classify_character, trim, utf16_length};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct ValueClassification {
    pub ambiguous_separator_id: Option<DecimalSeparatorId>, // The separator a number could read either way, for its column to settle.
    pub boolean_pair_id: Option<&'static str>,               // Such as 'yes/no', whatever the word's case.
    pub currency_symbol_id: Option<&'static str>,
    pub date_order_id: Option<DateOrderId>,                  // The order the value proves.
    pub decimal_separator_id: Option<DecimalSeparatorId>,    // The separator the value proves is the decimal one.
    pub format_id: Option<FormatId>,
    pub has_leading_zero: bool, // A whole number written with a leading zero, as an identifier such as '007' is.
    pub is_ambiguous: bool,     // The value could be read two ways, and only its column can settle which.
    pub is_scientific: bool,
    pub numeric_measure: Option<NumericMeasure>,
    pub temporal_result: Option<TemporalResult>, // Also on a whole number that reads as a compact date, such as '20260101', for its column to settle.
    pub type_key: TypeKey,
    pub units_id: Option<UnitsId>,
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

// Words that mean no value in any column, text included.
const DEFINITE_NULL_VALUE_STRINGS: [&str; 8] = ["\\N", "NULL", "Null", "null", "NAN", "NaN", "nan", "#N/A"];

// Words that mean no value in a number, date or boolean column, but can be real text. The last two are the en dash and
// the em dash.
const AMBIGUOUS_NULL_VALUE_STRINGS: [&str; 17] = ["NA", "na", "N/A", "n/a", "N.A.", "n.a.", "None", "NONE", "none", "NIL", "Nil", "nil", "-", "--", "---", "\u{2013}", "\u{2014}"];

const BOOLEAN_PAIRS: [(&str, &str, &str); 9] = [
    ("TRUE", "FALSE", "true/false"),
    ("True", "False", "true/false"),
    ("true", "false", "true/false"),
    ("YES", "NO", "yes/no"),
    ("Yes", "No", "yes/no"),
    ("yes", "no", "yes/no"),
    ("ON", "OFF", "on/off"),
    ("On", "Off", "on/off"),
    ("on", "off", "on/off"),
];
const MAX_BOOLEAN_WORD_LENGTH: usize = 5;
const MAX_NULL_WORD_LENGTH: usize = 4; // In bytes. A dash outside ASCII takes three.
const MAX_TEXT_FORMAT_LENGTH: usize = 50;

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

/// No null word starts with a digit or is longer than the longest of them, so most values are turned away without being
/// compared with each word.
pub fn is_void_value(trimmed_value: &str) -> bool {
    match trimmed_value.as_bytes().first() {
        None => true,
        Some(first_byte) if first_byte.is_ascii_digit() || trimmed_value.len() > MAX_NULL_WORD_LENGTH => false,
        Some(_) => DEFINITE_NULL_VALUE_STRINGS.contains(&trimmed_value) || AMBIGUOUS_NULL_VALUE_STRINGS.contains(&trimmed_value),
    }
}

/// No value in any column, text included, such as 'NULL'.
pub fn is_definite_null_value(trimmed_value: &str) -> bool {
    trimmed_value.len() <= MAX_NULL_WORD_LENGTH && DEFINITE_NULL_VALUE_STRINGS.contains(&trimmed_value)
}

/// Says what kind of value this is, for counting across a whole column, or None when the value is void.
pub fn classify_value(value: Option<&str>) -> Option<ValueClassification> {
    classify_trimmed_value(trim(value?))
}

/// For a caller that has trimmed the value already, so it is not trimmed again.
pub fn classify_trimmed_value(trimmed_value: &str) -> Option<ValueClassification> {
    if is_void_value(trimmed_value) {
        return None;
    }

    if let Some(boolean_pair_id) = find_boolean_pair_id(trimmed_value) {
        return Some(ValueClassification { boolean_pair_id: Some(boolean_pair_id), ..construct_classification(TypeKey::Boolean, Some(trimmed_value.to_string())) });
    }

    if let Some(numeric_classification) = classify_numeric_value(trimmed_value) {
        return Some(ValueClassification {
            ambiguous_separator_id: numeric_classification.ambiguous_separator_id,
            boolean_pair_id: None,
            currency_symbol_id: numeric_classification.currency_symbol_id,
            date_order_id: None,
            decimal_separator_id: numeric_classification.decimal_separator_id,
            format_id: Some(numeric_classification.format_id),
            has_leading_zero: numeric_classification.has_leading_zero,
            is_ambiguous: numeric_classification.is_ambiguous,
            is_scientific: numeric_classification.is_scientific,
            numeric_measure: Some(numeric_classification.numeric_measure),
            temporal_result: read_compact_temporal_value(trimmed_value),
            type_key: numeric_classification.type_key,
            units_id: Some(numeric_classification.units_id),
        });
    }

    let Some(temporal_result) = infer_temporal_value(trimmed_value, None) else {
        return Some(construct_classification(TypeKey::StringPlain, build_text_format_id(trimmed_value)));
    };
    let date_order_evidence = determine_date_order_evidence(trimmed_value, temporal_result.format);
    Some(ValueClassification {
        date_order_id: match date_order_evidence {
            Some(DateOrderEvidence::Proven(date_order_id)) => Some(date_order_id),
            _ => None,
        },
        is_ambiguous: date_order_evidence == Some(DateOrderEvidence::Ambiguous),
        temporal_result: Some(temporal_result),
        ..construct_classification(temporal_result.subtype.type_key(), Some(describe_temporal_format(trimmed_value, temporal_result.format)))
    })
}

/// Finds the word pair a boolean value belongs to, such as 'yes/no' for 'No', or None when the value is not a boolean.
pub fn find_boolean_pair_id(trimmed_value: &str) -> Option<&'static str> {
    if trimmed_value.len() > MAX_BOOLEAN_WORD_LENGTH {
        return None;
    }
    BOOLEAN_PAIRS.iter().find(|(true_word, false_word, _)| trimmed_value == *true_word || trimmed_value == *false_word).map(|pair| pair.2)
}

/// Reads a boolean word, such as 'Yes' or 'off', or None when the value is not one.
pub(super) fn read_boolean_value(trimmed_value: &str) -> Option<bool> {
    if trimmed_value.len() > MAX_BOOLEAN_WORD_LENGTH {
        return None;
    }
    BOOLEAN_PAIRS.iter().find_map(|(true_word, false_word, _)| if trimmed_value == *true_word { Some(true) } else if trimmed_value == *false_word { Some(false) } else { None })
}

/// Describes how text is written: a capital letter is an 'X', a small letter an 'x', a digit a '9', and everything else
/// stays as it is. So 'AB-1234' and 'CD-5678' share 'XX-9999'. Longer text, such as a note, has no shape worth counting.
pub fn build_text_format_id(trimmed_value: &str) -> Option<String> {
    if utf16_length(trimmed_value) > MAX_TEXT_FORMAT_LENGTH {
        return None;
    }
    let mut format_id = String::with_capacity(trimmed_value.len());
    for character in trimmed_value.chars() {
        format_id.push(match character {
            '0'..='9' => '9',
            'A'..='Z' => 'X',
            'a'..='z' => 'x',
            _ if character.is_ascii() => character,
            _ => describe_other_character(character),
        });
    }
    Some(format_id)
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

fn construct_classification(type_key: TypeKey, format_text: Option<String>) -> ValueClassification {
    let format_id = format_text.map(FormatId::Text);
    ValueClassification {
        ambiguous_separator_id: None,
        boolean_pair_id: None,
        currency_symbol_id: None,
        date_order_id: None,
        decimal_separator_id: None,
        format_id,
        has_leading_zero: false,
        is_ambiguous: false,
        is_scientific: false,
        numeric_measure: None,
        temporal_result: None,
        type_key,
        units_id: None,
    }
}

// Letters with no case, such as Chinese characters, count as capitals.
fn describe_other_character(character: char) -> char {
    match classify_character(character) {
        CharacterClass::CaselessLetter | CharacterClass::UpperLetter => 'X',
        CharacterClass::Digit => '9',
        CharacterClass::LowerLetter => 'x',
        CharacterClass::Other => character,
    }
}
