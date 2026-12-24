//! Audits and converts records inside WebAssembly, so that no value crosses into JavaScript to be read there. An audit
//! hands over only what it found in each column, and a load hands over each column's values already read as its type.

use std::borrow::Cow;

use serde::Serialize;
use serde::ser::SerializeMap;
use wasm_bindgen::prelude::*;

use crate::inference::classification::is_void_value;
use crate::inference::column_profile::ValueDistribution;
use crate::inference::column_tally::{ColumnLocale, ColumnSummary, ColumnTally, DateReading, NumericReading};
use crate::inference::conversion::{ColumnConversion, StoreValue, convert_value, derive_unit};
use crate::inference::{DataTypeId, DateOrderId, DecimalSeparatorId, trim};
use crate::{RecordBatch, RecordReader};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Audit

/// Reads delimited text a chunk at a time, as `RecordReader` does, and counts each value into its column's audit
/// rather than handing it over. The first record can be held back, because whether it is a header is decided once
/// every record after it has been counted, by the caller, which also words the columns' labels from it.
#[wasm_bindgen]
pub struct RecordAuditor {
    reader: RecordReader,
    tallies: Vec<ColumnTally>,
    holds_leading_record: bool,
    is_leading_record: bool,
    leading_record: Option<Vec<Option<String>>>,
    data_record_count: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuditOutput<'a> {
    columns: Vec<ColumnOutput<'a>>,
    data_record_count: u64,
}

// A column as dpuse-shared's 'ColumnAuditConfig' names its items, so the caller can copy them across. What the caller
// works out is left out: the label, whether the column has missing values, and the column of its units. An item the
// column does not have is left out.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ColumnOutput<'a> {
    blank_value_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_subtype_id: Option<&'a str>,
    data_type_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    date_order_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    date_readings: Option<DateReadingsOutput<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    decimal_separator_id: Option<char>,
    empty_value_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    format_issue_ids: Option<Vec<&'a str>>,
    inference_counts: Counts<'a, &'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invalid_distinct_value_count: Option<u64>,
    invalid_frequent_values: Counts<'a, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invalid_value_count: Option<u64>,
    invalid_values: Pairs<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_categorical: Option<bool>,
    null_value_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    null_word_value_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    numeric_readings: Option<NumericReadingsOutput<'a>>,
    plain_number_value_count: u64,
    unit_counts: &'a [(&'static str, u64)], // A list, not an object, because the caller needs the order the units came in.
    valid_formats: Counts<'a, String>,
    #[serde(flatten)]
    digit_ranges: DigitRangesOutput,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_max_size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_min_size: Option<f64>,
    valid_value_count: u64,
    value_count: u64,
    #[serde(flatten)]
    value_distribution: DistributionOutput<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DigitRangesOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_max_decimals: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_max_whole_digits: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_min_decimals: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_min_whole_digits: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DistributionOutput<'a> {
    #[serde(skip_serializing_if = "is_false")]
    valid_counts_are_estimated: bool,
    valid_distinct_value_count: u64,
    valid_frequent_values: Counts<'a, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_highest_values: Option<&'a [(String, u64)]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_is_unique: Option<bool>,
    valid_least_frequent_values: Counts<'a, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_lowest_values: Option<&'a [(String, u64)]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_single_value_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_value_bin_outliers: Option<OutliersOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_value_bin_scale_id: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_value_bins: Option<Vec<BinOutput<'a>>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OutliersOutput {
    above_count: u64,
    below_count: u64,
    is_estimated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BinOutput<'a> {
    count: u64,
    lower_value: &'a str,
    upper_value: &'a str,
}

#[derive(Serialize)]
struct NumericReadingsOutput<'a> {
    #[serde(rename = ",")]
    comma: NumericReadingOutput<'a>,
    #[serde(rename = ".")]
    point: NumericReadingOutput<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NumericReadingOutput<'a> {
    data_subtype_id: &'a str,
    #[serde(flatten)]
    digit_ranges: DigitRangesOutput,
    #[serde(flatten)]
    value_distribution: DistributionOutput<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DateReadingsOutput<'a> {
    day_first: DateReadingOutput<'a>,
    month_first: DateReadingOutput<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DateReadingOutput<'a> {
    valid_formats: Counts<'a, String>,
    #[serde(flatten)]
    value_distribution: DistributionOutput<'a>,
}

// Counts by key, handed over as an object, as the TypeScript audit keeps them.
struct Counts<'a, K>(&'a [(K, u64)]);

// Text by key, handed over as an object.
struct Pairs<'a>(&'a [(String, &'static str)]);

// ── Conversion

/// Reads delimited text a chunk at a time, as `RecordReader` does, and reads each value as its column's type, so a
/// load is handed numbers, dates and booleans a column at a time rather than text a value at a time.
#[wasm_bindgen]
pub struct RecordConverter {
    reader: RecordReader,
    columns: Vec<ConverterColumn>,
    skips_leading_record: bool,
    is_leading_record: bool,
    leading_record: Option<Vec<Option<String>>>, // The header left out, kept for the caller to check against the one it expects.
    pending_columns: Vec<ConvertedColumn>,       // The values read since the last batch that held any.
    pending_record_count: u32,
    records_per_batch: u32,
}

struct ConverterColumn {
    conversion: ColumnConversion,
    is_unit: bool,       // Holds the unit of each number in the column it comes from.
    source_index: usize, // The position, in a record, of the value the column reads.
}

/// The values of the records completed by one call of `RecordConverter`, a column at a time. Each part is moved out, so
/// it can be taken only once.
#[wasm_bindgen]
pub struct ConvertedBatch {
    columns: Vec<ConvertedColumn>,
    record_count: u32,
}

// One column's values. Every column has a state for each record. A number or a time is in 'numbers', at its record's
// place. A whole number too large to be exact there is in 'big_ints', which holds only those, in record order. Text is
// joined into 'text', and each record's ends at its entry in 'text_ends', counted in UTF-16 code units.
#[derive(Default)]
struct ConvertedColumn {
    big_ints: Vec<i64>,
    invalid_value_count: u32, // Values that hold something and do not fit the column's type, which are left out.
    numbers: Vec<f64>,
    states: Vec<u8>,
    text: String,
    text_ends: Vec<u32>,
    text_length: u32,
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

// A converter column's kind is its type, in the low three bits, with the flags that say how it is read.
const KIND_TYPE_MASK: u16 = 0b111;
const KIND_TEXT: u16 = 1;
const KIND_BOOLEAN: u16 = 2;
const KIND_NUMERIC: u16 = 3;
const KIND_TEMPORAL: u16 = 4;
const KIND_UNIT: u16 = 5;
const KIND_WHOLE_NUMBER_FLAG: u16 = 1 << 3;
const KIND_DECIMAL_COMMA_FLAG: u16 = 1 << 4;
const KIND_DECIMAL_POINT_FLAG: u16 = 1 << 5;
const KIND_DAY_FIRST_FLAG: u16 = 1 << 6;
const KIND_MONTH_FIRST_FLAG: u16 = 1 << 7;
const KIND_BLANK_VALUES_ARE_EMPTY_FLAG: u16 = 1 << 8;
const KIND_NULL_WORDS_ARE_EMPTY_FLAG: u16 = 1 << 9;

const STATE_NULL: u8 = 0;
const STATE_VALUE: u8 = 1; // For a boolean, true.
const STATE_OTHER: u8 = 2; // For a boolean, false. For a number, one held in 'big_ints'.

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

#[wasm_bindgen]
impl RecordAuditor {
    /// 'holds_leading_record' keeps the first record out of the counts until `complete` is told whether it is data.
    #[wasm_bindgen(constructor)]
    pub fn new(delimiter: u8, holds_leading_record: bool) -> RecordAuditor {
        RecordAuditor { reader: RecordReader::new(delimiter), tallies: Vec::new(), holds_leading_record, is_leading_record: true, leading_record: None, data_record_count: 0 }
    }

    /// Reads a chunk and gives how many records it completed.
    #[wasm_bindgen(js_name = pushChunk)]
    pub fn push_chunk(&mut self, chunk: &[u8]) -> u32 {
        let batch = self.reader.push_chunk(chunk);
        self.audit_batch(&batch)
    }

    /// Ends the read, as `RecordReader::finish` does, and gives how many records that completed.
    pub fn finish(&mut self, is_complete: bool) -> u32 {
        let batch = self.reader.finish(is_complete);
        self.audit_batch(&batch)
    }

    #[wasm_bindgen(getter, js_name = byteCount)]
    pub fn byte_count(&self) -> f64 {
        self.reader.byte_count()
    }

    #[wasm_bindgen(getter, js_name = emptyLineCount)]
    pub fn empty_line_count(&self) -> u32 {
        self.reader.empty_line_count()
    }

    #[wasm_bindgen(getter, js_name = issueCount)]
    pub fn issue_count(&self) -> u32 {
        self.reader.issue_count()
    }

    #[wasm_bindgen(getter, js_name = lineCount)]
    pub fn line_count(&self) -> u32 {
        self.reader.line_count()
    }

    #[wasm_bindgen(getter, js_name = nonUniformRecordCount)]
    pub fn non_uniform_record_count(&self) -> u32 {
        self.reader.non_uniform_record_count()
    }

    #[wasm_bindgen(getter, js_name = recordCount)]
    pub fn record_count(&self) -> u32 {
        self.reader.record_count()
    }

    #[wasm_bindgen(getter, js_name = replacementCharacterCount)]
    pub fn replacement_character_count(&self) -> u32 {
        self.reader.replacement_character_count()
    }

    #[wasm_bindgen(js_name = takeIssues)]
    pub fn take_issues(&mut self) -> Result<JsValue, JsValue> {
        self.reader.take_issues()
    }

    /// The first record, when it was held back, with null for a value that has nothing written.
    #[wasm_bindgen(js_name = leadingRecord)]
    pub fn leading_record(&self) -> Result<JsValue, JsValue> {
        serialize(&self.leading_record)
    }

    /// Each column's counts by type key so far, for the caller to tell a header from data.
    #[wasm_bindgen(js_name = inferenceCounts)]
    pub fn inference_counts(&self) -> Result<JsValue, JsValue> {
        serialize(&self.tallies.iter().map(|tally| Counts(tally.inference_counts())).collect::<Vec<_>>())
    }

    /// Completes every column and frees the auditor. 'counts_leading_record' says the record held back is data, so it
    /// is counted, last, as the TypeScript audit counts it. The decimal separator and the date order are the locale's,
    /// which settle a column whose values prove neither. 'labels' are the columns' names, which can support a column's
    /// holding categories.
    pub fn complete(mut self, counts_leading_record: bool, is_decimal_comma: bool, is_day_first: bool, labels: Vec<String>) -> Result<JsValue, JsValue> {
        let locale = ColumnLocale {
            date_order_id: if is_day_first { DateOrderId::DayFirst } else { DateOrderId::MonthFirst },
            decimal_separator_id: if is_decimal_comma { DecimalSeparatorId::Comma } else { DecimalSeparatorId::Point },
        };
        let (data_record_count, summaries) = self.complete_columns(counts_leading_record, locale, &labels);
        serialize(&AuditOutput { columns: summaries.iter().map(describe_column).collect(), data_record_count })
    }
}

#[wasm_bindgen]
impl RecordConverter {
    /// 'kinds' says how each column is read and 'source_indexes' which value of a record it reads, so a column of units
    /// can read the numbers of another. 'skips_leading_record' leaves out a header. Records are gathered until there are
    /// 'records_per_batch' of them, because a store pays for every batch it is handed, and one call often reads few.
    #[wasm_bindgen(constructor)]
    pub fn new(delimiter: u8, skips_leading_record: bool, kinds: &[u16], source_indexes: &[u32], records_per_batch: u32) -> RecordConverter {
        let columns: Vec<ConverterColumn> =
            kinds.iter().zip(source_indexes).map(|(kind, source_index)| construct_converter_column(*kind, *source_index as usize)).collect();
        let pending_columns = columns.iter().map(|_| ConvertedColumn::default()).collect();
        RecordConverter {
            reader: RecordReader::new(delimiter),
            columns,
            skips_leading_record,
            is_leading_record: true,
            leading_record: None,
            pending_columns,
            pending_record_count: 0,
            records_per_batch,
        }
    }

    /// The header left out, once it has been read, with null for a value that has nothing written.
    #[wasm_bindgen(js_name = leadingRecord)]
    pub fn leading_record(&self) -> Result<JsValue, JsValue> {
        serialize(&self.leading_record)
    }

    /// The records gathered so far, once there are enough of them. Until then the batch is empty.
    #[wasm_bindgen(js_name = pushChunk)]
    pub fn push_chunk(&mut self, chunk: &[u8]) -> ConvertedBatch {
        let batch = self.reader.push_chunk(chunk);
        self.convert_batch(&batch);
        if self.pending_record_count < self.records_per_batch {
            return ConvertedBatch { columns: Vec::new(), record_count: 0 };
        }
        self.take_pending_batch()
    }

    pub fn finish(&mut self, is_complete: bool) -> ConvertedBatch {
        let batch = self.reader.finish(is_complete);
        self.convert_batch(&batch);
        self.take_pending_batch()
    }

    #[wasm_bindgen(getter, js_name = byteCount)]
    pub fn byte_count(&self) -> f64 {
        self.reader.byte_count()
    }

    #[wasm_bindgen(getter, js_name = emptyLineCount)]
    pub fn empty_line_count(&self) -> u32 {
        self.reader.empty_line_count()
    }

    #[wasm_bindgen(getter, js_name = issueCount)]
    pub fn issue_count(&self) -> u32 {
        self.reader.issue_count()
    }

    #[wasm_bindgen(getter, js_name = lineCount)]
    pub fn line_count(&self) -> u32 {
        self.reader.line_count()
    }

    #[wasm_bindgen(getter, js_name = nonUniformRecordCount)]
    pub fn non_uniform_record_count(&self) -> u32 {
        self.reader.non_uniform_record_count()
    }

    #[wasm_bindgen(getter, js_name = recordCount)]
    pub fn record_count(&self) -> u32 {
        self.reader.record_count()
    }

    #[wasm_bindgen(getter, js_name = replacementCharacterCount)]
    pub fn replacement_character_count(&self) -> u32 {
        self.reader.replacement_character_count()
    }

    #[wasm_bindgen(js_name = takeIssues)]
    pub fn take_issues(&mut self) -> Result<JsValue, JsValue> {
        self.reader.take_issues()
    }
}

#[wasm_bindgen]
impl ConvertedBatch {
    /// How many records the batch holds, the header left out.
    #[wasm_bindgen(getter, js_name = recordCount)]
    pub fn record_count(&self) -> u32 {
        self.record_count
    }

    /// Each column's count of values that hold something and do not fit its type, so were left out.
    #[wasm_bindgen(js_name = invalidValueCounts)]
    pub fn invalid_value_counts(&self) -> Vec<u32> {
        self.columns.iter().map(|column| column.invalid_value_count).collect()
    }

    #[wasm_bindgen(js_name = takeBigInts)]
    pub fn take_big_ints(&mut self, column_index: usize) -> Vec<i64> {
        core::mem::take(&mut self.columns[column_index].big_ints)
    }

    #[wasm_bindgen(js_name = takeNumbers)]
    pub fn take_numbers(&mut self, column_index: usize) -> Vec<f64> {
        core::mem::take(&mut self.columns[column_index].numbers)
    }

    #[wasm_bindgen(js_name = takeStates)]
    pub fn take_states(&mut self, column_index: usize) -> Vec<u8> {
        core::mem::take(&mut self.columns[column_index].states)
    }

    #[wasm_bindgen(js_name = takeText)]
    pub fn take_text(&mut self, column_index: usize) -> String {
        core::mem::take(&mut self.columns[column_index].text)
    }

    #[wasm_bindgen(js_name = takeTextEnds)]
    pub fn take_text_ends(&mut self, column_index: usize) -> Vec<u32> {
        core::mem::take(&mut self.columns[column_index].text_ends)
    }
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Records

// The values of a batch's records, in order. A value with nothing written, such as ',,', is None, and an empty quoted
// value, '""', is empty text, so the two can still be told apart.
fn list_batch_values(batch: &RecordBatch) -> Vec<Option<&str>> {
    let value_byte_ends = list_value_byte_ends(&batch.text, &batch.value_ends);
    let mut values = Vec::with_capacity(value_byte_ends.len());
    let mut value_start = 0;
    for (value_index, value_byte_end) in value_byte_ends.iter().enumerate() {
        let value_end = *value_byte_end as usize;
        values.push(if value_end == value_start && batch.value_quoted[value_index] != 1 { None } else { Some(&batch.text[value_start..value_end]) });
        value_start = value_end;
    }
    values
}

// A batch says where each value ends in UTF-16 code units, for JavaScript. In text that is all ASCII, which most is,
// those are also the ends in bytes. Otherwise the text is walked once to find them.
fn list_value_byte_ends<'a>(text: &str, value_ends: &'a [u32]) -> Cow<'a, [u32]> {
    if text.is_ascii() {
        return Cow::Borrowed(value_ends);
    }
    let mut value_byte_ends = Vec::with_capacity(value_ends.len());
    let mut characters = text.char_indices();
    let mut unit_count = 0;
    for value_end in value_ends {
        while unit_count < *value_end {
            let Some((_, character)) = characters.next() else { break };
            unit_count += character.len_utf16() as u32;
        }
        value_byte_ends.push(characters.offset() as u32);
    }
    Cow::Owned(value_byte_ends)
}

// ── Audit

impl RecordAuditor {
    fn audit_batch(&mut self, batch: &RecordBatch) -> u32 {
        let values = list_batch_values(batch);
        let mut record_start = 0;
        for record_value_count in &batch.record_value_counts {
            let record = &values[record_start..record_start + *record_value_count as usize];
            record_start += record.len();
            if self.is_leading_record && self.holds_leading_record {
                self.leading_record = Some(record.iter().map(|value| value.map(str::to_string)).collect());
            } else {
                self.data_record_count += 1;
                tally_record(&mut self.tallies, record.iter().copied());
            }
            self.is_leading_record = false;
        }
        batch.record_value_counts.len() as u32
    }

    // A record held back still gives the item its columns, so a header wider than every record under it has a column
    // for each of its values.
    fn complete_columns(&mut self, counts_leading_record: bool, locale: ColumnLocale, labels: &[String]) -> (u64, Vec<ColumnSummary>) {
        if let Some(leading_record) = self.leading_record.take() {
            if counts_leading_record {
                self.data_record_count += 1;
                tally_record(&mut self.tallies, leading_record.iter().map(Option::as_deref));
            } else if self.tallies.len() < leading_record.len() {
                self.tallies.resize_with(leading_record.len(), ColumnTally::new);
            }
        }
        let data_record_count = self.data_record_count;
        let summaries = core::mem::take(&mut self.tallies)
            .into_iter()
            .enumerate()
            .map(|(column_index, tally)| tally.complete(locale, labels.get(column_index).map_or("", String::as_str), data_record_count))
            .collect();
        (data_record_count, summaries)
    }
}

// Every value of a record has a column, the ones with nothing written included.
fn tally_record<'a>(tallies: &mut Vec<ColumnTally>, record: impl ExactSizeIterator<Item = Option<&'a str>>) {
    if tallies.len() < record.len() {
        tallies.resize_with(record.len(), ColumnTally::new);
    }
    for (tally, value) in tallies.iter_mut().zip(record) {
        tally.tally_value(value);
    }
}

fn describe_column(summary: &ColumnSummary) -> ColumnOutput<'_> {
    ColumnOutput {
        blank_value_count: summary.blank_value_count,
        data_subtype_id: summary.data_subtype_id,
        data_type_id: summary.data_type_id.as_str(),
        date_order_id: summary.date_order_id.map(DateOrderId::as_str),
        date_readings: summary.date_readings.as_ref().map(|readings| DateReadingsOutput { day_first: describe_date_reading(&readings.day_first), month_first: describe_date_reading(&readings.month_first) }),
        decimal_separator_id: summary.decimal_separator_id.map(DecimalSeparatorId::as_char),
        empty_value_count: summary.empty_value_count,
        format_issue_ids: summary.format_issue_ids.as_ref().map(|format_issue_ids| format_issue_ids.iter().map(|format_issue_id| format_issue_id.as_str()).collect()),
        inference_counts: Counts(&summary.inference_counts),
        invalid_distinct_value_count: summary.invalid_distinct_value_count,
        invalid_frequent_values: Counts(&summary.invalid_frequent_values),
        invalid_value_count: summary.invalid_value_count,
        invalid_values: Pairs(&summary.invalid_values),
        is_categorical: summary.is_categorical,
        null_value_count: summary.null_value_count,
        null_word_value_count: summary.null_word_value_count,
        numeric_readings: summary.numeric_readings.as_ref().map(|readings| NumericReadingsOutput { comma: describe_numeric_reading(&readings.comma), point: describe_numeric_reading(&readings.point) }),
        plain_number_value_count: summary.plain_number_value_count,
        unit_counts: &summary.unit_counts,
        valid_formats: Counts(&summary.valid_formats),
        digit_ranges: DigitRangesOutput {
            valid_max_decimals: summary.valid_max_decimals,
            valid_max_whole_digits: summary.valid_max_whole_digits,
            valid_min_decimals: summary.valid_min_decimals,
            valid_min_whole_digits: summary.valid_min_whole_digits,
        },
        valid_max_size: summary.valid_max_size,
        valid_min_size: summary.valid_min_size,
        valid_value_count: summary.valid_value_count,
        value_count: summary.value_count,
        value_distribution: describe_distribution(&summary.value_distribution),
    }
}

fn describe_numeric_reading(reading: &NumericReading) -> NumericReadingOutput<'_> {
    NumericReadingOutput {
        data_subtype_id: reading.data_subtype_id,
        digit_ranges: DigitRangesOutput {
            valid_max_decimals: reading.valid_max_decimals,
            valid_max_whole_digits: reading.valid_max_whole_digits,
            valid_min_decimals: reading.valid_min_decimals,
            valid_min_whole_digits: reading.valid_min_whole_digits,
        },
        value_distribution: describe_distribution(&reading.value_distribution),
    }
}

fn describe_date_reading(reading: &DateReading) -> DateReadingOutput<'_> {
    DateReadingOutput { valid_formats: Counts(&reading.valid_formats), value_distribution: describe_distribution(&reading.value_distribution) }
}

fn describe_distribution(distribution: &ValueDistribution) -> DistributionOutput<'_> {
    DistributionOutput {
        valid_counts_are_estimated: distribution.valid_counts_are_estimated,
        valid_distinct_value_count: distribution.valid_distinct_value_count,
        valid_frequent_values: Counts(&distribution.valid_frequent_values),
        valid_highest_values: distribution.valid_highest_values.as_deref(),
        valid_is_unique: distribution.valid_is_unique,
        valid_least_frequent_values: Counts(&distribution.valid_least_frequent_values),
        valid_lowest_values: distribution.valid_lowest_values.as_deref(),
        valid_single_value_count: distribution.valid_single_value_count,
        valid_value_bin_outliers: distribution.valid_value_bin_outliers.map(|outliers| OutliersOutput { above_count: outliers.above_count, below_count: outliers.below_count, is_estimated: outliers.is_estimated }),
        valid_value_bin_scale_id: distribution.valid_value_bins_are_log_scale.then_some("log"),
        valid_value_bins: distribution.valid_value_bins.as_ref().map(|bins| bins.iter().map(|bin| BinOutput { count: bin.count, lower_value: &bin.lower_value, upper_value: &bin.upper_value }).collect()),
    }
}

impl<K: Serialize> Serialize for Counts<'_, K> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, count) in self.0 {
            map.serialize_entry(key, count)?;
        }
        map.end()
    }
}

impl Serialize for Pairs<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, text) in self.0 {
            map.serialize_entry(key, text)?;
        }
        map.end()
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

// Maps become plain objects, as the TypeScript audit's are. An item left out stays undefined.
fn serialize<T: Serialize>(value: &T) -> Result<JsValue, JsValue> {
    value.serialize(&serde_wasm_bindgen::Serializer::new().serialize_maps_as_objects(true)).map_err(|error| JsValue::from_str(&error.to_string()))
}

// ── Conversion

fn construct_converter_column(kind: u16, source_index: usize) -> ConverterColumn {
    let has_flag = |flag: u16| kind & flag != 0;
    let kind_type = kind & KIND_TYPE_MASK;
    ConverterColumn {
        conversion: ColumnConversion {
            blank_values_are_empty: has_flag(KIND_BLANK_VALUES_ARE_EMPTY_FLAG),
            data_type_id: match kind_type {
                KIND_TEXT | KIND_UNIT => DataTypeId::String,
                KIND_BOOLEAN => DataTypeId::Boolean,
                KIND_NUMERIC => DataTypeId::Numeric,
                KIND_TEMPORAL => DataTypeId::Temporal,
                _ => DataTypeId::Unknown,
            },
            date_order_id: if has_flag(KIND_DAY_FIRST_FLAG) {
                Some(DateOrderId::DayFirst)
            } else if has_flag(KIND_MONTH_FIRST_FLAG) {
                Some(DateOrderId::MonthFirst)
            } else {
                None
            },
            decimal_separator_id: if has_flag(KIND_DECIMAL_COMMA_FLAG) {
                Some(DecimalSeparatorId::Comma)
            } else if has_flag(KIND_DECIMAL_POINT_FLAG) {
                Some(DecimalSeparatorId::Point)
            } else {
                None
            },
            is_whole_number_column: has_flag(KIND_WHOLE_NUMBER_FLAG),
            null_words_are_empty: has_flag(KIND_NULL_WORDS_ARE_EMPTY_FLAG),
        },
        is_unit: kind_type == KIND_UNIT,
        source_index,
    }
}

impl RecordConverter {
    // A record too short to reach a column has no value there.
    fn convert_batch(&mut self, batch: &RecordBatch) {
        let values = list_batch_values(batch);
        let mut record_start = 0;
        for record_value_count in &batch.record_value_counts {
            let record = &values[record_start..record_start + *record_value_count as usize];
            record_start += record.len();
            let is_skipped = self.is_leading_record && self.skips_leading_record;
            self.is_leading_record = false;
            if is_skipped {
                self.leading_record = Some(record.iter().map(|value| value.map(str::to_string)).collect());
                continue;
            }
            self.pending_record_count += 1;
            for (column, converted_column) in self.columns.iter().zip(&mut self.pending_columns) {
                let value = record.get(column.source_index).copied().flatten();
                if column.is_unit {
                    converted_column.push_text(derive_unit(value));
                } else {
                    let store_value = convert_value(value, &column.conversion);
                    // A value that is no value, such as 'NULL', fits any type, so only one that holds something counts.
                    if store_value.is_none() && value.is_some_and(|value| !is_void_value(trim(value))) {
                        converted_column.invalid_value_count += 1;
                    }
                    converted_column.push_value(store_value, column.conversion.data_type_id);
                }
            }
        }
    }

    fn take_pending_batch(&mut self) -> ConvertedBatch {
        let empty_columns = self.columns.iter().map(|_| ConvertedColumn::default()).collect();
        let columns = core::mem::replace(&mut self.pending_columns, empty_columns);
        ConvertedBatch { columns, record_count: core::mem::take(&mut self.pending_record_count) }
    }
}

impl ConvertedColumn {
    fn push_value(&mut self, store_value: Option<StoreValue>, data_type_id: DataTypeId) {
        match store_value {
            Some(StoreValue::Text(text)) => self.push_text(Some(text)),
            None if data_type_id == DataTypeId::String => self.push_text(None),
            Some(StoreValue::Boolean(boolean)) => self.states.push(if boolean { STATE_VALUE } else { STATE_OTHER }),
            Some(StoreValue::Number(number) | StoreValue::Milliseconds(number)) => {
                self.numbers.push(number);
                self.states.push(STATE_VALUE);
            }
            Some(StoreValue::BigInt(integer_value)) => {
                self.big_ints.push(integer_value);
                self.numbers.push(0.0);
                self.states.push(STATE_OTHER);
            }
            None => {
                if matches!(data_type_id, DataTypeId::Numeric | DataTypeId::Temporal) {
                    self.numbers.push(0.0);
                }
                self.states.push(STATE_NULL);
            }
        }
    }

    fn push_text(&mut self, text: Option<&str>) {
        if let Some(text) = text {
            self.text.push_str(text);
            self.text_length += if text.is_ascii() { text.len() as u32 } else { text.encode_utf16().count() as u32 };
        }
        self.text_ends.push(self.text_length);
        self.states.push(if text.is_some() { STATE_VALUE } else { STATE_NULL });
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    const LOCALE: ColumnLocale = ColumnLocale { date_order_id: DateOrderId::DayFirst, decimal_separator_id: DecimalSeparatorId::Point };

    #[test]
    fn audits_records_a_column_at_a_time_and_holds_the_first_back() {
        let mut auditor = RecordAuditor::new(b',', true);
        assert_eq!(auditor.push_chunk("Name,Amount,Café\nAda,1.5,é\nGrace,,\"\"\nLin".as_bytes()), 3);
        assert_eq!(auditor.push_chunk(b"us,$20,x,extra\n"), 1);
        assert_eq!(auditor.finish(true), 0);
        assert_eq!(auditor.leading_record, Some(vec![Some("Name".to_string()), Some("Amount".to_string()), Some("Café".to_string())]));

        let (data_record_count, summaries) = auditor.complete_columns(false, LOCALE, &["Name".to_string(), "Amount".to_string()]);
        assert_eq!(data_record_count, 3);
        assert_eq!(summaries.len(), 4);
        assert_eq!((summaries[0].data_type_id, summaries[0].valid_value_count), (DataTypeId::String, 3));
        assert_eq!((summaries[1].data_type_id, summaries[1].valid_value_count, summaries[1].empty_value_count), (DataTypeId::Numeric, 2, 1));
        assert_eq!((summaries[1].unit_counts.clone(), summaries[1].plain_number_value_count), (vec![("$", 1)], 2));
        assert_eq!((summaries[2].value_count, summaries[2].blank_value_count, summaries[2].empty_value_count), (2, 1, 0));
        assert_eq!((summaries[3].value_count, summaries[3].empty_value_count), (1, 2));
    }

    #[test]
    fn counts_the_record_held_back_when_it_is_data_and_keeps_the_columns_of_a_wider_header() {
        let mut auditor = RecordAuditor::new(b';', true);
        auditor.push_chunk(b"1;2\n3;4\n");
        auditor.finish(true);
        let (data_record_count, summaries) = auditor.complete_columns(true, LOCALE, &[]);
        assert_eq!((data_record_count, summaries[0].valid_value_count), (2, 2));

        let mut auditor = RecordAuditor::new(b',', true);
        auditor.push_chunk(b"a,b,c\n1\n");
        auditor.finish(true);
        let (_, summaries) = auditor.complete_columns(false, LOCALE, &[]);
        assert_eq!(summaries.iter().map(|summary| summary.data_type_id).collect::<Vec<_>>(), vec![DataTypeId::Numeric, DataTypeId::Unknown, DataTypeId::Unknown]);

        let mut auditor = RecordAuditor::new(b',', false);
        auditor.push_chunk(b"1\n2\n");
        auditor.finish(true);
        assert_eq!(auditor.leading_record, None);
        assert_eq!(auditor.complete_columns(false, LOCALE, &[]).0, 2);
    }

    #[test]
    fn converts_each_column_as_its_kind_says() {
        let kinds = [KIND_TEXT, KIND_NUMERIC | KIND_DECIMAL_COMMA_FLAG, KIND_UNIT, KIND_BOOLEAN, KIND_TEMPORAL | KIND_DAY_FIRST_FLAG, KIND_NUMERIC | KIND_WHOLE_NUMBER_FLAG, 0];
        let mut converter = RecordConverter::new(b';', true, &kinds, &[0, 1, 1, 2, 3, 4, 0], 1);
        let mut batch = converter.push_chunk("name;amount;ok;when;id\n é ;€1,5;yes;03/04/2024;9007199254740993\nNULL;x;no;;1.5\n\"\";50%;;20260101;7\nshort\n".as_bytes());
        assert_eq!(batch.record_count(), 4);
        assert_eq!(converter.leading_record, Some(["name", "amount", "ok", "when", "id"].map(|value| Some(value.to_string())).to_vec()));
        // 'x' is not a number, '1.5' is not whole, and no value fits a column of no type. 'NULL' and '""' are no value.
        assert_eq!(batch.invalid_value_counts(), vec![0, 1, 0, 0, 0, 1, 2]);

        assert_eq!((batch.take_text(0), batch.take_text_ends(0), batch.take_states(0)), (" é short".to_string(), vec![3, 3, 3, 8], vec![1, 0, 1, 1]));
        assert_eq!((batch.take_numbers(1), batch.take_states(1)), (vec![1.5, 0.0, 0.5, 0.0], vec![1, 0, 1, 0]));
        assert_eq!((batch.take_text(2), batch.take_text_ends(2), batch.take_states(2)), ("€%".to_string(), vec![1, 1, 2, 2], vec![1, 0, 1, 0]));
        assert_eq!(batch.take_states(3), vec![1, 2, 0, 0]);
        assert_eq!((batch.take_numbers(4), batch.take_states(4)), (vec![1_712_102_400_000.0, 0.0, 1_767_225_600_000.0, 0.0], vec![1, 0, 1, 0]));
        assert_eq!((batch.take_numbers(5), batch.take_big_ints(5), batch.take_states(5)), (vec![0.0, 0.0, 7.0, 0.0], vec![9_007_199_254_740_993], vec![2, 0, 1, 0]));
        assert_eq!(batch.take_states(6), vec![0, 0, 0, 0]);
        assert_eq!(converter.finish(true).record_count(), 0);
    }

    #[test]
    fn gathers_records_until_a_batch_is_full_and_hands_over_the_rest_at_the_end() {
        let mut converter = RecordConverter::new(b',', true, &[KIND_NUMERIC], &[0], 3);
        assert_eq!(converter.push_chunk(b"n\n1\nx\n").record_count(), 0);
        let mut batch = converter.push_chunk(b"3\n4\n5");
        assert_eq!((batch.record_count(), batch.invalid_value_counts()), (4, vec![1]));
        assert_eq!((batch.take_numbers(0), batch.take_states(0)), (vec![1.0, 0.0, 3.0, 4.0], vec![1, 0, 1, 1]));
        let mut rest = converter.finish(true);
        assert_eq!((rest.record_count(), rest.invalid_value_counts(), rest.take_numbers(0)), (1, vec![0], vec![5.0]));
    }
}
