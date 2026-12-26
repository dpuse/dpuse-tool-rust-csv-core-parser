//! Audits and converts records inside WebAssembly, so that no value crosses into JavaScript to be read there. An audit
//! hands over only what it found in each column, and a load hands over each column's values already read as its type.

use std::borrow::Cow;

use serde::Serialize;
use serde::ser::SerializeMap;
use wasm_bindgen::prelude::*;

use crate::inference::classification::is_void_value;
use crate::inference::column_profile::ValueDistribution;
use crate::inference::column_tally::{ColumnLocale, ColumnSummary, ColumnTally, DateReading, DeclaredType, NumericReading};
use crate::inference::conversion::{ColumnConversion, StoreValue, convert_value, derive_unit};
use crate::inference::text_formats::TextFormatId;
use crate::inference::{DataTypeId, DateOrderId, DecimalSeparatorId, trim};
use crate::{RecordBatch, RecordSource, serialize_issues};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Audit

/// Reads delimited text a chunk at a time, through a parser's reader, and counts each value into its column's audit
/// rather than handing it over. The first record can be held back, because whether it is a header is decided once
/// every record after it has been counted, by the caller, which also words the columns' labels from it.
#[wasm_bindgen]
pub struct RecordAuditor {
    reader: Box<dyn RecordSource>,
    tallies: Vec<ColumnTally>,
    holds_leading_record: bool,
    is_leading_record: bool,
    leading_record: Option<Vec<Option<String>>>,
    data_record_count: u64,
    audit_duration: f64, // In milliseconds, the part of every read spent counting values, so it can be told from reading them.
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
    #[serde(skip_serializing_if = "is_false")]
    is_type_declared: bool,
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

/// Reads delimited text a chunk at a time, through a parser's reader, and reads each value as its column's type, so a
/// load is handed numbers, dates and booleans a column at a time rather than text a value at a time.
#[wasm_bindgen]
pub struct RecordConverter {
    reader: Box<dyn RecordSource>,
    columns: Vec<ConverterColumn>,
    skips_leading_record: bool,
    is_leading_record: bool,
    leading_record: Option<Vec<Option<String>>>, // The header left out, kept for the caller to check against the one it expects.
    pending_columns: Vec<ConvertedColumn>,       // The values read since the last batch that held any.
    pending_record_count: u32,
    records_per_batch: u32,
    conversion_duration: f64, // In milliseconds, the part of every read spent reading values as their columns' types.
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

const MILLISECONDS_PER_DAY: f64 = 86_400_000.0;

const STATE_NULL: u8 = 0;
const STATE_VALUE: u8 = 1; // For a boolean, true.
const STATE_OTHER: u8 = 2; // For a boolean, false. For a number, one held in 'big_ints'.

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// A parser constructs an auditor or a converter around its own reader, and exports a function that does so, because
// JavaScript cannot hand a reader over.
impl RecordAuditor {
    /// 'holds_leading_record' keeps the first record out of the counts until `complete` is told whether it is data.
    pub fn new(reader: Box<dyn RecordSource>, holds_leading_record: bool) -> RecordAuditor {
        RecordAuditor { reader, tallies: Vec::new(), holds_leading_record, is_leading_record: true, leading_record: None, data_record_count: 0, audit_duration: 0.0 }
    }
}

impl RecordConverter {
    /// 'kinds' says how each column is read and 'source_indexes' which value of a record it reads, so a column of units
    /// can read the numbers of another. 'skips_leading_record' leaves out a header. Records are gathered until there are
    /// 'records_per_batch' of them, because a store pays for every batch it is handed, and one call often reads few.
    pub fn new(reader: Box<dyn RecordSource>, skips_leading_record: bool, kinds: &[u16], source_indexes: &[u32], records_per_batch: u32) -> RecordConverter {
        let columns: Vec<ConverterColumn> =
            kinds.iter().zip(source_indexes).map(|(kind, source_index)| construct_converter_column(*kind, *source_index as usize)).collect();
        let pending_columns = columns.iter().map(|_| ConvertedColumn::default()).collect();
        RecordConverter {
            reader,
            columns,
            skips_leading_record,
            is_leading_record: true,
            leading_record: None,
            pending_columns,
            pending_record_count: 0,
            records_per_batch,
            conversion_duration: 0.0,
        }
    }
}

#[wasm_bindgen]
impl RecordAuditor {
    /// Reads a chunk and gives how many records it completed.
    #[wasm_bindgen(js_name = pushChunk)]
    pub fn push_chunk(&mut self, chunk: &[u8]) -> u32 {
        let batch = self.reader.push_chunk(chunk);
        self.time_audit_batch(&batch)
    }

    /// Ends the read, as `RecordSource::finish` does, and gives how many records that completed.
    pub fn finish(&mut self, is_complete: bool) -> u32 {
        let batch = self.reader.finish(is_complete);
        self.time_audit_batch(&batch)
    }

    /// In milliseconds, the part of the reads so far spent counting values into their columns. The clock is read
    /// around each chunk's records, not each value, so timing costs nothing that shows.
    #[wasm_bindgen(getter, js_name = auditDuration)]
    pub fn audit_duration(&self) -> f64 {
        self.audit_duration
    }

    #[wasm_bindgen(getter, js_name = byteCount)]
    pub fn byte_count(&self) -> f64 {
        self.reader.counts().byte_count
    }

    #[wasm_bindgen(getter, js_name = emptyLineCount)]
    pub fn empty_line_count(&self) -> u32 {
        self.reader.counts().empty_line_count
    }

    #[wasm_bindgen(getter, js_name = issueCount)]
    pub fn issue_count(&self) -> u32 {
        self.reader.counts().issue_count
    }

    #[wasm_bindgen(getter, js_name = lineCount)]
    pub fn line_count(&self) -> u32 {
        self.reader.counts().line_count
    }

    #[wasm_bindgen(getter, js_name = nonUniformRecordCount)]
    pub fn non_uniform_record_count(&self) -> u32 {
        self.reader.counts().non_uniform_record_count
    }

    #[wasm_bindgen(getter, js_name = recordCount)]
    pub fn record_count(&self) -> u32 {
        self.reader.counts().record_count
    }

    #[wasm_bindgen(getter, js_name = replacementCharacterCount)]
    pub fn replacement_character_count(&self) -> u32 {
        self.reader.counts().replacement_character_count
    }

    #[wasm_bindgen(js_name = takeIssues)]
    pub fn take_issues(&mut self) -> Result<JsValue, JsValue> {
        serialize_issues(self.reader.take_issues())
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
    /// holding categories. 'declared_type_ids' and 'declared_subtype_ids' are the types the item's source states, by
    /// column, each empty where it states none. A column with one takes it in place of the type its values suggest.
    pub fn complete(
        mut self,
        counts_leading_record: bool,
        is_decimal_comma: bool,
        is_day_first: bool,
        labels: Vec<String>,
        declared_type_ids: Vec<String>,
        declared_subtype_ids: Vec<String>,
    ) -> Result<JsValue, JsValue> {
        let locale = ColumnLocale {
            date_order_id: if is_day_first { DateOrderId::DayFirst } else { DateOrderId::MonthFirst },
            decimal_separator_id: if is_decimal_comma { DecimalSeparatorId::Comma } else { DecimalSeparatorId::Point },
        };
        let declared_types: Vec<Option<DeclaredType>> =
            declared_type_ids.iter().enumerate().map(|(column_index, type_id)| read_declared_type(type_id, declared_subtype_ids.get(column_index).map_or("", String::as_str))).collect();
        let (data_record_count, summaries) = self.complete_columns(counts_leading_record, locale, &labels, &declared_types);
        serialize(&AuditOutput { columns: summaries.iter().map(describe_column).collect(), data_record_count })
    }
}

#[wasm_bindgen]
impl RecordConverter {
    /// The header left out, once it has been read, with null for a value that has nothing written.
    #[wasm_bindgen(js_name = leadingRecord)]
    pub fn leading_record(&self) -> Result<JsValue, JsValue> {
        serialize(&self.leading_record)
    }

    /// The records gathered so far, once there are enough of them. Until then the batch is empty.
    #[wasm_bindgen(js_name = pushChunk)]
    pub fn push_chunk(&mut self, chunk: &[u8]) -> ConvertedBatch {
        let batch = self.reader.push_chunk(chunk);
        self.time_convert_batch(&batch);
        if self.pending_record_count < self.records_per_batch {
            return ConvertedBatch { columns: Vec::new(), record_count: 0 };
        }
        self.take_pending_batch()
    }

    pub fn finish(&mut self, is_complete: bool) -> ConvertedBatch {
        let batch = self.reader.finish(is_complete);
        self.time_convert_batch(&batch);
        self.take_pending_batch()
    }

    /// In milliseconds, the part of the reads so far spent reading values as their columns' types. The clock is read
    /// around each chunk's records, not each value, so timing costs nothing that shows.
    #[wasm_bindgen(getter, js_name = conversionDuration)]
    pub fn conversion_duration(&self) -> f64 {
        self.conversion_duration
    }

    #[wasm_bindgen(getter, js_name = byteCount)]
    pub fn byte_count(&self) -> f64 {
        self.reader.counts().byte_count
    }

    #[wasm_bindgen(getter, js_name = emptyLineCount)]
    pub fn empty_line_count(&self) -> u32 {
        self.reader.counts().empty_line_count
    }

    #[wasm_bindgen(getter, js_name = issueCount)]
    pub fn issue_count(&self) -> u32 {
        self.reader.counts().issue_count
    }

    #[wasm_bindgen(getter, js_name = lineCount)]
    pub fn line_count(&self) -> u32 {
        self.reader.counts().line_count
    }

    #[wasm_bindgen(getter, js_name = nonUniformRecordCount)]
    pub fn non_uniform_record_count(&self) -> u32 {
        self.reader.counts().non_uniform_record_count
    }

    #[wasm_bindgen(getter, js_name = recordCount)]
    pub fn record_count(&self) -> u32 {
        self.reader.counts().record_count
    }

    #[wasm_bindgen(getter, js_name = replacementCharacterCount)]
    pub fn replacement_character_count(&self) -> u32 {
        self.reader.counts().replacement_character_count
    }

    #[wasm_bindgen(js_name = takeIssues)]
    pub fn take_issues(&mut self) -> Result<JsValue, JsValue> {
        serialize_issues(self.reader.take_issues())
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

    // ── Arrow ─ A column as Apache Arrow keeps it, for a store that takes Arrow, so no value is read in JavaScript. A
    // column's values are taken before its validity, because a time that is not a moment has no value.

    /// A bit for each record, lowest bit first, set where the column has a value.
    #[wasm_bindgen(js_name = takeArrowValidity)]
    pub fn take_arrow_validity(&mut self, column_index: usize) -> Vec<u8> {
        pack_bits(&self.columns[column_index].states, |state| state != STATE_NULL)
    }

    #[wasm_bindgen(js_name = countArrowNulls)]
    pub fn count_arrow_nulls(&self, column_index: usize) -> u32 {
        self.columns[column_index].states.iter().filter(|state| **state == STATE_NULL).count() as u32
    }

    /// A bit for each record, set for true.
    #[wasm_bindgen(js_name = takeArrowBooleans)]
    pub fn take_arrow_booleans(&mut self, column_index: usize) -> Vec<u8> {
        pack_bits(&self.columns[column_index].states, |state| state == STATE_VALUE)
    }

    /// Decimal numbers. A whole number too large to be exact as a number is written as the nearest number.
    #[wasm_bindgen(js_name = takeArrowNumbers)]
    pub fn take_arrow_numbers(&mut self, column_index: usize) -> Vec<f64> {
        let column = &mut self.columns[column_index];
        let mut big_ints = column.big_ints.iter();
        for (number, state) in column.numbers.iter_mut().zip(&column.states) {
            if *state == STATE_OTHER {
                *number = big_ints.next().copied().unwrap_or(0) as f64;
            }
        }
        core::mem::take(&mut column.numbers)
    }

    /// Whole numbers, each exact in 64 bits.
    #[wasm_bindgen(js_name = takeArrowWholeNumbers)]
    pub fn take_arrow_whole_numbers(&mut self, column_index: usize) -> Vec<i64> {
        let column = &self.columns[column_index];
        let mut big_ints = column.big_ints.iter();
        let read_whole_number = |(number, state): (&f64, &u8)| if *state == STATE_OTHER { big_ints.next().copied().unwrap_or(0) } else { *number as i64 };
        column.numbers.iter().zip(&column.states).map(read_whole_number).collect()
    }

    /// Dates as day numbers since 1970, or with 'is_time' times as the milliseconds of their day.
    #[wasm_bindgen(js_name = takeArrowDays)]
    pub fn take_arrow_days(&mut self, column_index: usize, is_time: bool) -> Vec<i32> {
        let column = &mut self.columns[column_index];
        clear_states_without_a_moment(column);
        let read_day = |milliseconds: &f64| {
            let milliseconds = round_as_javascript(*milliseconds);
            (if is_time { milliseconds.rem_euclid(MILLISECONDS_PER_DAY) } else { (milliseconds / MILLISECONDS_PER_DAY).floor() }) as i32
        };
        column.numbers.iter().map(read_day).collect()
    }

    /// Dates and times as milliseconds since 1970.
    #[wasm_bindgen(js_name = takeArrowTimestamps)]
    pub fn take_arrow_timestamps(&mut self, column_index: usize) -> Vec<i64> {
        let column = &mut self.columns[column_index];
        clear_states_without_a_moment(column);
        column.numbers.iter().map(|milliseconds| round_as_javascript(*milliseconds) as i64).collect()
    }

    /// Where each value of the column's text starts, in bytes, and where the last ends. Taken before the text.
    #[wasm_bindgen(js_name = takeArrowTextOffsets)]
    pub fn take_arrow_text_offsets(&mut self, column_index: usize) -> Vec<i32> {
        let column = &self.columns[column_index];
        let value_byte_ends = list_value_byte_ends(&column.text, &column.text_ends);
        core::iter::once(0).chain(value_byte_ends.iter().map(|value_byte_end| *value_byte_end as i32)).collect()
    }

    /// The column's text as one run of UTF-8 bytes.
    #[wasm_bindgen(js_name = takeArrowTextBytes)]
    pub fn take_arrow_text_bytes(&mut self, column_index: usize) -> Vec<u8> {
        core::mem::take(&mut self.columns[column_index].text).into_bytes()
    }
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Clock ─ In milliseconds. WebAssembly has no clock of its own, so it reads JavaScript's, which a worker has too. The
// tests run outside WebAssembly, where that clock cannot be called, and read the system's.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = performance, js_name = now)]
    fn read_clock() -> f64;
}

#[cfg(not(target_arch = "wasm32"))]
fn read_clock() -> f64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static STARTED_AT: OnceLock<Instant> = OnceLock::new();
    STARTED_AT.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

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
    fn time_audit_batch(&mut self, batch: &RecordBatch) -> u32 {
        let started_at = read_clock();
        let record_count = self.audit_batch(batch);
        self.audit_duration += read_clock() - started_at;
        record_count
    }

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
    fn complete_columns(&mut self, counts_leading_record: bool, locale: ColumnLocale, labels: &[String], declared_types: &[Option<DeclaredType>]) -> (u64, Vec<ColumnSummary>) {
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
            .map(|(column_index, tally)| tally.complete(locale, labels.get(column_index).map_or("", String::as_str), data_record_count, declared_types.get(column_index).copied().flatten()))
            .collect();
        (data_record_count, summaries)
    }
}

// The type a source states for a column, from the ids JavaScript hands over. None when it states no type. A subtype
// that is not one of the type's own is left out, so the column takes the type's default.
fn read_declared_type(type_id: &str, subtype_id: &str) -> Option<DeclaredType> {
    const NUMERIC_SUBTYPE_IDS: [&str; 3] = ["integer", "decimal", "bigint"];
    const TEMPORAL_SUBTYPE_IDS: [&str; 3] = ["date", "dateTime", "time"];
    let find_subtype_id = |subtype_ids: &[&'static str]| subtype_ids.iter().copied().find(|id| *id == subtype_id);
    let (data_type_id, data_subtype_id) = match type_id {
        "boolean" => (DataTypeId::Boolean, None),
        "numeric" => (DataTypeId::Numeric, find_subtype_id(&NUMERIC_SUBTYPE_IDS)),
        "string" => (DataTypeId::String, if subtype_id == "plain" { Some("plain") } else { TextFormatId::from_id(subtype_id).map(TextFormatId::as_str) }),
        "temporal" => (DataTypeId::Temporal, find_subtype_id(&TEMPORAL_SUBTYPE_IDS)),
        _ => return None,
    };
    Some(DeclaredType { data_subtype_id, data_type_id })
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
        is_type_declared: summary.is_type_declared,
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
    fn time_convert_batch(&mut self, batch: &RecordBatch) {
        let started_at = read_clock();
        self.convert_batch(batch);
        self.conversion_duration += read_clock() - started_at;
    }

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

// A bit for each state, lowest bit first, set where 'is_set' says, as Arrow keeps a column of bits.
fn pack_bits(states: &[u8], is_set: impl Fn(u8) -> bool) -> Vec<u8> {
    let mut bits = vec![0u8; states.len().div_ceil(8)];
    for (index, state) in states.iter().enumerate() {
        if is_set(*state) {
            bits[index >> 3] |= 1 << (index & 7);
        }
    }
    bits
}

// A time that is not a moment, such as one out of range, has no value in a store.
fn clear_states_without_a_moment(column: &mut ConvertedColumn) {
    for (milliseconds, state) in column.numbers.iter().zip(&mut column.states) {
        if !milliseconds.is_finite() {
            *state = STATE_NULL;
        }
    }
}

// JavaScript's 'Math.round' takes a half towards positive infinity, where Rust's 'round' takes it away from zero.
fn round_as_javascript(number: f64) -> f64 {
    (number + 0.5).floor()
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
    use crate::RecordCounts;
    use crate::inference::tests::{read_fixture, read_locale};

    const LOCALE: ColumnLocale = ColumnLocale { date_order_id: DateOrderId::DayFirst, decimal_separator_id: DecimalSeparatorId::Point };

    // A reader for these tests alone, so they depend on no one parser's reader. It splits the text on the delimiter and
    // on '\n', and reads '""' as an empty quoted value, which is all the tests write.
    struct TestSource {
        delimiter: u8,
        pending_bytes: Vec<u8>, // The start of a line whose end has yet to arrive.
    }

    impl TestSource {
        fn read_lines(&mut self, is_final: bool) -> RecordBatch {
            let mut batch = RecordBatch { text: String::new(), value_ends: Vec::new(), value_quoted: Vec::new(), record_value_counts: Vec::new() };
            let mut text_length = 0;
            let delimiter = self.delimiter;
            let bytes = core::mem::take(&mut self.pending_bytes);
            let mut rest: &[u8] = &bytes;
            loop {
                let line = match rest.iter().position(|&byte| byte == b'\n') {
                    Some(line_length) => {
                        let line = &rest[..line_length];
                        rest = &rest[line_length + 1..];
                        line
                    }
                    None if is_final && !rest.is_empty() => core::mem::take(&mut rest),
                    None => break,
                };
                let mut value_count = 0;
                for value_bytes in line.split(|&byte| byte == delimiter) {
                    let value = std::str::from_utf8(value_bytes).unwrap();
                    let is_quoted = value == "\"\"";
                    if !is_quoted {
                        batch.text.push_str(value);
                        text_length += value.encode_utf16().count() as u32;
                    }
                    batch.value_ends.push(text_length);
                    batch.value_quoted.push(u8::from(is_quoted));
                    value_count += 1;
                }
                batch.record_value_counts.push(value_count);
            }
            self.pending_bytes = rest.to_vec();
            batch
        }
    }

    impl RecordSource for TestSource {
        fn push_chunk(&mut self, chunk: &[u8]) -> RecordBatch {
            self.pending_bytes.extend_from_slice(chunk);
            self.read_lines(false)
        }

        fn finish(&mut self, _is_complete: bool) -> RecordBatch {
            self.read_lines(true)
        }

        fn counts(&self) -> RecordCounts {
            RecordCounts::default()
        }

        fn take_issues(&mut self) -> Vec<crate::RecordIssue> {
            Vec::new()
        }
    }

    fn construct_source(delimiter: u8) -> Box<dyn RecordSource> {
        Box::new(TestSource { delimiter, pending_bytes: Vec::new() })
    }

    #[test]
    fn audits_records_a_column_at_a_time_and_holds_the_first_back() {
        let mut auditor = RecordAuditor::new(construct_source(b','), true);
        assert_eq!(auditor.push_chunk("Name,Amount,Café\nAda,1.5,é\nGrace,,\"\"\nLin".as_bytes()), 3);
        assert_eq!(auditor.push_chunk(b"us,$20,x,extra\n"), 1);
        assert_eq!(auditor.finish(true), 0);
        assert_eq!(auditor.leading_record, Some(vec![Some("Name".to_string()), Some("Amount".to_string()), Some("Café".to_string())]));

        let (data_record_count, summaries) = auditor.complete_columns(false, LOCALE, &["Name".to_string(), "Amount".to_string()], &[]);
        assert_eq!(data_record_count, 3);
        assert_eq!(summaries.len(), 4);
        assert_eq!((summaries[0].data_type_id, summaries[0].valid_value_count), (DataTypeId::String, 3));
        assert_eq!((summaries[1].data_type_id, summaries[1].valid_value_count, summaries[1].empty_value_count), (DataTypeId::Numeric, 2, 1));
        assert_eq!((summaries[1].unit_counts.clone(), summaries[1].plain_number_value_count), (vec![("$", 1)], 2));
        assert_eq!((summaries[2].value_count, summaries[2].blank_value_count, summaries[2].empty_value_count), (2, 1, 0));
        assert_eq!((summaries[3].value_count, summaries[3].empty_value_count), (1, 2));
    }

    #[test]
    fn times_the_audit_and_the_conversion_apart_from_the_read() {
        let text = "Name,Amount\n".to_string() + &"Ada,1.5\n".repeat(50_000);

        let mut auditor = RecordAuditor::new(construct_source(b','), true);
        assert_eq!(auditor.audit_duration(), 0.0);
        auditor.push_chunk(text.as_bytes());
        auditor.finish(true);
        assert!(auditor.audit_duration() > 0.0);

        let mut converter = RecordConverter::new(construct_source(b','), true, &[KIND_TEXT, KIND_NUMERIC], &[0, 1], 1);
        assert_eq!(converter.conversion_duration(), 0.0);
        converter.push_chunk(text.as_bytes());
        converter.finish(true);
        assert!(converter.conversion_duration() > 0.0);
    }

    #[test]
    fn counts_the_record_held_back_when_it_is_data_and_keeps_the_columns_of_a_wider_header() {
        let mut auditor = RecordAuditor::new(construct_source(b';'), true);
        auditor.push_chunk(b"1;2\n3;4\n");
        auditor.finish(true);
        let (data_record_count, summaries) = auditor.complete_columns(true, LOCALE, &[], &[]);
        assert_eq!((data_record_count, summaries[0].valid_value_count), (2, 2));

        let mut auditor = RecordAuditor::new(construct_source(b','), true);
        auditor.push_chunk(b"a,b,c\n1\n");
        auditor.finish(true);
        let (_, summaries) = auditor.complete_columns(false, LOCALE, &[], &[]);
        assert_eq!(summaries.iter().map(|summary| summary.data_type_id).collect::<Vec<_>>(), vec![DataTypeId::Numeric, DataTypeId::Unknown, DataTypeId::Unknown]);

        let mut auditor = RecordAuditor::new(construct_source(b','), false);
        auditor.push_chunk(b"1\n2\n");
        auditor.finish(true);
        assert_eq!(auditor.leading_record, None);
        assert_eq!(auditor.complete_columns(false, LOCALE, &[], &[]).0, 2);
    }

    #[test]
    fn converts_each_column_as_its_kind_says() {
        let kinds = [KIND_TEXT, KIND_NUMERIC | KIND_DECIMAL_COMMA_FLAG, KIND_UNIT, KIND_BOOLEAN, KIND_TEMPORAL | KIND_DAY_FIRST_FLAG, KIND_NUMERIC | KIND_WHOLE_NUMBER_FLAG, 0];
        let mut converter = RecordConverter::new(construct_source(b';'), true, &kinds, &[0, 1, 1, 2, 3, 4, 0], 1);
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

    // The profile cases the TypeScript is held to as well, in `dpuse-engine/tests/fixtures/inferenceCases.json`. Each
    // column is described as it is handed to JavaScript, so the names and shapes of its items are checked too.
    #[test]
    fn profiles_each_column_case_as_it_is_handed_over() {
        const PROFILE_KEYS: [&str; 22] = [
            "validDistinctValueCount",
            "validFrequentValues",
            "validLeastFrequentValues",
            "validSingleValueCount",
            "validIsUnique",
            "validCountsAreEstimated",
            "validLowestValues",
            "validHighestValues",
            "validValueBins",
            "validValueBinScaleId",
            "validValueBinOutliers",
            "validMinSize",
            "validMaxSize",
            "validMinWholeDigits",
            "validMaxWholeDigits",
            "validMinDecimals",
            "validMaxDecimals",
            "invalidDistinctValueCount",
            "invalidFrequentValues",
            "invalidValues",
            "numericReadings",
            "dateReadings",
        ];
        let fixture = read_fixture();
        let mut failures = Vec::new();
        for case in fixture["profileCases"].as_array().unwrap() {
            let values = case["values"].as_array().unwrap();
            let mut tally = ColumnTally::new();
            for value in values {
                tally.tally_value(value.as_str());
            }
            let summary = tally.complete(read_locale(case["locale"].as_str().unwrap()), "Column 1", values.len() as u64, None);
            let described = serde_json::to_value(describe_column(&summary)).unwrap();
            let actual: serde_json::Map<String, serde_json::Value> =
                PROFILE_KEYS.iter().filter_map(|key| described.get(*key).map(|value| (key.to_string(), read_numbers_alike(value)))).collect();
            let expected = read_numbers_alike(&case["expected"]);
            if serde_json::Value::Object(actual.clone()) != expected {
                failures.push(format!("{}\n  expected {expected}\n  actual   {}", case["name"], serde_json::Value::Object(actual)));
            }
        }
        assert!(failures.is_empty(), "{} profile cases differ:\n{}", failures.len(), failures.join("\n"));
    }

    // A count is a whole number here and any number in JavaScript, so 3 and 3.0 are read as the same number.
    fn read_numbers_alike(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Number(number) => serde_json::json!(number.as_f64()),
            serde_json::Value::Array(items) => serde_json::Value::Array(items.iter().map(read_numbers_alike).collect()),
            serde_json::Value::Object(entries) => serde_json::Value::Object(entries.iter().map(|(key, entry)| (key.clone(), read_numbers_alike(entry))).collect()),
            other => other.clone(),
        }
    }

    #[test]
    fn takes_the_type_a_source_states_and_counts_the_values_that_do_not_fit_it() {
        let mut auditor = RecordAuditor::new(construct_source(b','), false);
        auditor.push_chunk(b"1,2024-01-05,7,a@b.co\nx,2024-02-06,8,no\n3,,9,c@d.org\n");
        auditor.finish(true);
        let declared_types = [
            read_declared_type("numeric", "decimal"),
            read_declared_type("string", ""),
            read_declared_type("", ""),
            read_declared_type("string", "email"),
        ];
        let (_, summaries) = auditor.complete_columns(false, LOCALE, &[], &declared_types);

        // 'x' is not a number, so it is invalid. Text fits every value, dates included.
        assert_eq!((summaries[0].data_type_id, summaries[0].data_subtype_id, summaries[0].invalid_value_count, summaries[0].is_type_declared), (DataTypeId::Numeric, Some("decimal"), Some(1), true));
        assert_eq!((summaries[1].data_type_id, summaries[1].data_subtype_id, summaries[1].invalid_value_count, summaries[1].is_type_declared), (DataTypeId::String, Some("plain"), Some(0), true));
        assert_eq!((summaries[2].data_type_id, summaries[2].data_subtype_id, summaries[2].is_type_declared), (DataTypeId::Numeric, Some("integer"), false));
        assert_eq!((summaries[3].data_type_id, summaries[3].data_subtype_id, summaries[3].is_type_declared), (DataTypeId::String, Some("email"), true));
    }

    #[test]
    fn hands_over_each_column_as_arrow_keeps_it() {
        let kinds = [KIND_TEXT, KIND_BOOLEAN, KIND_NUMERIC, KIND_NUMERIC | KIND_WHOLE_NUMBER_FLAG, KIND_TEMPORAL, KIND_TEMPORAL, KIND_TEMPORAL];
        let mut converter = RecordConverter::new(construct_source(b','), false, &kinds, &[0, 1, 2, 3, 4, 4, 4], 100);
        let text = "café,true,1.5,7,1969-12-31T23:59:59Z\n,,,,\nab,false,9007199254740993,9007199254740993,2024-03-01T12:00:00Z\n";
        converter.push_chunk(text.as_bytes());
        let mut batch = converter.finish(true);

        assert_eq!(batch.take_arrow_text_offsets(0), [0, 5, 5, 7]);
        assert_eq!(batch.take_arrow_text_bytes(0), "caféab".as_bytes());
        assert_eq!(batch.take_arrow_booleans(1), [0b001]);
        assert_eq!(batch.take_arrow_numbers(2), [1.5, 0.0, 9_007_199_254_740_992.0]);
        assert_eq!(batch.take_arrow_whole_numbers(3), [7, 0, 9_007_199_254_740_993]);
        assert_eq!(batch.take_arrow_days(4, false), [-1, 0, 19_783]);
        assert_eq!(batch.take_arrow_days(5, true), [86_399_000, 0, 43_200_000]);
        assert_eq!(batch.take_arrow_timestamps(6), [-1000, 0, 1_709_294_400_000]);
        for column_index in 0..kinds.len() {
            assert_eq!(batch.count_arrow_nulls(column_index), 1);
            assert_eq!(batch.take_arrow_validity(column_index), [0b101]);
        }
    }

    #[test]
    fn gathers_records_until_a_batch_is_full_and_hands_over_the_rest_at_the_end() {
        let mut converter = RecordConverter::new(construct_source(b','), true, &[KIND_NUMERIC], &[0], 3);
        assert_eq!(converter.push_chunk(b"n\n1\nx\n").record_count(), 0);
        let mut batch = converter.push_chunk(b"3\n4\n5");
        assert_eq!((batch.record_count(), batch.invalid_value_counts()), (4, vec![1]));
        assert_eq!((batch.take_numbers(0), batch.take_states(0)), (vec![1.0, 0.0, 3.0, 4.0], vec![1, 0, 1, 1]));
        let mut rest = converter.finish(true);
        assert_eq!((rest.record_count(), rest.invalid_value_counts(), rest.take_numbers(0)), (1, vec![0], vec![5.0]));
    }
}
