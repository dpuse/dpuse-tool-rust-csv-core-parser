//! The cases the TypeScript is held to as well, in `dpuse-engine/tests/fixtures/inferenceCases.json`. They are read from
//! the dpuse-engine repository beside this one, or from the file INFERENCE_CASES_PATH names.

use serde_json::{Value, json};

use super::classification::{ValueClassification, classify_value, is_void_value};
use super::column_tally::{ColumnLocale, ColumnSummary, ColumnTally};
use super::conversion::{ColumnConversion, StoreValue, convert_value};
use super::numeric::NumericValue;
use super::{DataTypeId, DateOrderId, DecimalSeparatorId, is_whitespace, trim};

// ── Tests ────────────────────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn whitespace_is_the_shared_set() {
    let fixture = read_fixture();
    let expected: Vec<u32> = fixture["whitespaceCodePoints"].as_array().unwrap().iter().map(|code_point| code_point.as_u64().unwrap() as u32).collect();
    let actual: Vec<u32> = (0..=0x10FFFF).filter(|code_point| char::from_u32(*code_point).is_some_and(is_whitespace)).collect();
    assert_eq!(actual, expected);
}

#[test]
fn classifies_each_value_case() {
    let fixture = read_fixture();
    let mut failures = Vec::new();
    for case in fixture["valueCases"].as_array().unwrap() {
        let value = case["value"].as_str().unwrap();
        if is_void_value(trim(value)) {
            continue; // Only a whole column counts a void value.
        }
        let classification = classify_value(Some(value)).unwrap();
        let mut actual = json!({ "value": value, "typeKey": classification.type_key.as_str(), "expected": describe_inferred_value(value, &classification) });
        if let Some(temporal_result) = classification.temporal_result.filter(|_| classification.numeric_measure.is_none()) {
            actual["format"] = json!(temporal_result.format);
            let format_text = classification.format_id.as_ref().map(|format_id| format_id.to_text());
            if format_text.as_deref() != Some(temporal_result.format) {
                actual["formatId"] = json!(format_text);
            }
        }
        if &actual != case {
            failures.push(format!("expected {case}\n  actual   {actual}"));
        }
    }
    assert!(failures.is_empty(), "{} value cases differ:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn audits_each_column_case() {
    let fixture = read_fixture();
    let mut failures = Vec::new();
    for case in fixture["columnCases"].as_array().unwrap() {
        let values = case["values"].as_array().unwrap();
        let mut tally = ColumnTally::new();
        for value in values {
            tally.tally_value(value.as_str());
        }
        let actual = describe_column(&tally.complete(read_locale(case["locale"].as_str().unwrap()), "Column 1", values.len() as u64, None));
        if actual != case["expected"] {
            failures.push(format!("{}\n  expected {}\n  actual   {actual}", case["name"], case["expected"]));
        }
    }
    assert!(failures.is_empty(), "{} column cases differ:\n{}", failures.len(), failures.join("\n"));
}

// The cases of the TypeScript's own tests of 'convertValue', in `dpuse-engine/tests/dataTypes/conversion.test.ts`.
#[test]
fn converts_values_as_their_column_reads_them() {
    let column = |data_type_id: DataTypeId| ColumnConversion { blank_values_are_empty: false, data_type_id, date_order_id: None, decimal_separator_id: None, is_whole_number_column: false, null_words_are_empty: false };
    let whole_number_column = ColumnConversion { is_whole_number_column: true, ..column(DataTypeId::Numeric) };
    let decimal_column = column(DataTypeId::Numeric);
    let comma_column = ColumnConversion { decimal_separator_id: Some(DecimalSeparatorId::Comma), ..decimal_column };
    let text_column = column(DataTypeId::String);
    let temporal_column = column(DataTypeId::Temporal);

    // Whole numbers beyond ±2^53 stay exact, and a value with a fraction does not fit a column of whole numbers.
    assert_eq!(convert_value(Some("9007199254740993"), &whole_number_column), Some(StoreValue::BigInt(9_007_199_254_740_993)));
    assert_eq!(convert_value(Some("1234567890123456789"), &whole_number_column), Some(StoreValue::BigInt(1_234_567_890_123_456_789)));
    assert_eq!(convert_value(Some("42"), &whole_number_column), Some(StoreValue::Number(42.0)));
    assert_eq!(convert_value(Some("1.5"), &whole_number_column), None);
    assert_eq!(convert_value(Some("1.5"), &decimal_column), Some(StoreValue::Number(1.5)));

    // A long decimal is rounded only as any number is, and a separator is read the column's way.
    assert_eq!(convert_value(Some("14.254177627300376"), &decimal_column), Some(StoreValue::Number(14.254_177_627_300_376)));
    assert_eq!(convert_value(Some("14,254177627300376"), &comma_column), Some(StoreValue::Number(14.254_177_627_300_376)));
    assert_eq!(convert_value(Some("1,234"), &comma_column), Some(StoreValue::Number(1.234)));
    assert_eq!(convert_value(Some("1,234"), &ColumnConversion { decimal_separator_id: Some(DecimalSeparatorId::Point), ..decimal_column }), Some(StoreValue::Number(1234.0)));
    assert_eq!(convert_value(Some("$5.25"), &decimal_column), Some(StoreValue::Number(5.25)));
    assert_eq!(convert_value(Some("abc"), &decimal_column), None);
    assert_eq!(convert_value(Some("NA"), &decimal_column), None);

    // Compact dates and date-times are read in a date column, as UTC.
    assert_eq!(convert_value(Some("20260101"), &temporal_column), Some(StoreValue::Milliseconds(1_767_225_600_000.0)));
    assert_eq!(convert_value(Some("20260101T123045Z"), &temporal_column), Some(StoreValue::Milliseconds(1_767_270_645_000.0)));
    assert_eq!(convert_value(Some("20260230"), &temporal_column), None);
    assert_eq!(convert_value(Some("03/04/2024"), &ColumnConversion { date_order_id: Some(DateOrderId::DayFirst), ..temporal_column }), Some(StoreValue::Milliseconds(1_712_102_400_000.0)));
    assert_eq!(convert_value(Some("03/04/2024"), &temporal_column), Some(StoreValue::Milliseconds(1_709_510_400_000.0)));

    assert_eq!(convert_value(Some(" Yes "), &column(DataTypeId::Boolean)), Some(StoreValue::Boolean(true)));
    assert_eq!(convert_value(Some("off"), &column(DataTypeId::Boolean)), Some(StoreValue::Boolean(false)));
    assert_eq!(convert_value(Some("maybe"), &column(DataTypeId::Boolean)), None);

    // Text is kept as written. A blank value and a null word are text unless the user chose otherwise, and 'NULL' never is.
    assert_eq!(convert_value(Some(" not an email "), &text_column), Some(StoreValue::Text(" not an email ")));
    assert_eq!(convert_value(Some(" "), &text_column), Some(StoreValue::Text(" ")));
    assert_eq!(convert_value(Some(" "), &ColumnConversion { blank_values_are_empty: true, ..text_column }), None);
    assert_eq!(convert_value(Some("NA"), &text_column), Some(StoreValue::Text("NA")));
    assert_eq!(convert_value(Some("NA"), &ColumnConversion { null_words_are_empty: true, ..text_column }), None);
    assert_eq!(convert_value(Some("NULL"), &text_column), None);
    assert_eq!(convert_value(None, &text_column), None);
    assert_eq!(convert_value(Some("1"), &column(DataTypeId::Unknown)), None);
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

pub(crate) fn read_fixture() -> Value {
    let path = std::env::var("INFERENCE_CASES_PATH").unwrap_or_else(|_| format!("{}/../../../../dpuse-engine/tests/fixtures/inferenceCases.json", env!("CARGO_MANIFEST_DIR")));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("The inference cases were not found at '{path}'. Set INFERENCE_CASES_PATH to the file. {error}"));
    serde_json::from_str(&text).unwrap()
}

// How the browser writes numbers and dates in each locale the cases use.
pub(crate) fn read_locale(locale: &str) -> ColumnLocale {
    match locale {
        "de-DE" => ColumnLocale { date_order_id: DateOrderId::DayFirst, decimal_separator_id: DecimalSeparatorId::Comma },
        "en-GB" => ColumnLocale { date_order_id: DateOrderId::DayFirst, decimal_separator_id: DecimalSeparatorId::Point },
        "en-US" => ColumnLocale { date_order_id: DateOrderId::MonthFirst, decimal_separator_id: DecimalSeparatorId::Point },
        _ => panic!("No locale '{locale}'."),
    }
}

// Only the items the column has, as the TypeScript test describes a column, so a case stating fewer or more fails.
fn describe_column(summary: &ColumnSummary) -> Value {
    let mut described = serde_json::Map::new();
    let counts = |entries: &mut dyn Iterator<Item = (String, u64)>| Value::Object(entries.map(|(key, count)| (key, json!(count))).collect());
    described.insert("dataTypeId".into(), json!(summary.data_type_id.as_str()));
    described.insert("inferenceCounts".into(), counts(&mut summary.inference_counts.iter().map(|(key, count)| (key.to_string(), *count))));
    described.insert("validFormats".into(), counts(&mut summary.valid_formats.iter().cloned()));
    described.insert("validValueCount".into(), json!(summary.valid_value_count));
    described.insert("blankValueCount".into(), json!(summary.blank_value_count));
    described.insert("emptyValueCount".into(), json!(summary.empty_value_count));
    described.insert("nullValueCount".into(), json!(summary.null_value_count));
    let mut insert_some = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            described.insert(key.into(), value);
        }
    };
    insert_some("dataSubtypeId", summary.data_subtype_id.map(|id| json!(id)));
    insert_some("invalidValueCount", summary.invalid_value_count.map(|count| json!(count)));
    insert_some("nullWordValueCount", summary.null_word_value_count.map(|count| json!(count)));
    insert_some("dateOrderId", summary.date_order_id.map(|id| json!(id.as_str())));
    insert_some("decimalSeparatorId", summary.decimal_separator_id.map(|id| json!(id.as_char().to_string())));
    insert_some("formatIssueIds", summary.format_issue_ids.as_ref().map(|ids| json!(ids.iter().map(|id| id.as_str()).collect::<Vec<_>>())));
    insert_some("isCategorical", summary.is_categorical.map(|is_categorical| json!(is_categorical)));
    Value::Object(described)
}

// The value as the cases state it: a boolean, a number, a whole number too large to be exact with an 'n' after it, text,
// or a date. A date with a time zone is stated as an instant, and any other date by its parts, because it is taken as
// UTC.
fn describe_inferred_value(value: &str, classification: &ValueClassification) -> Value {
    if classification.boolean_pair_id.is_some() {
        return json!(matches!(trim(value).to_ascii_lowercase().as_str(), "true" | "yes" | "on"));
    }
    if let Some(numeric_measure) = classification.numeric_measure {
        return match numeric_measure.numeric_value {
            NumericValue::BigInt(number) => json!(format!("{number}n")),
            NumericValue::Number(number) if number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0 => json!(number as i64),
            NumericValue::Number(number) => json!(number),
        };
    }
    let Some(temporal_result) = classification.temporal_result else {
        return json!(trim(value));
    };
    let milliseconds = temporal_result.milliseconds as i64;
    let (days, day_milliseconds) = (milliseconds.div_euclid(86_400_000), milliseconds.rem_euclid(86_400_000));
    let (year, month, day) = read_civil_date(days);
    let (hour, minute, second, millisecond) = (day_milliseconds / 3_600_000, day_milliseconds / 60_000 % 60, day_milliseconds / 1000 % 60, day_milliseconds % 1000);
    if temporal_result.format.ends_with(['z', 'Z']) {
        json!(format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millisecond:03}Z"))
    } else {
        json!(format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{millisecond:03}"))
    }
}

// The year, month and day of a count of days from 1 January 1970.
fn read_civil_date(days: i64) -> (i64, i64, i64) {
    let shifted_days = days + 719_468;
    let era = shifted_days.div_euclid(146_097);
    let day_of_era = shifted_days.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    (year_of_era + era * 400 + i64::from(month <= 2), month, day_of_year - (153 * shifted_month + 2) / 5 + 1)
}
