//! What a column of values is, as `columnTally.ts` works it out: each value is classified and counted, and once every
//! value has been counted the column settles how it reads ambiguous values and takes its type.
//!
//! A profile of the column is kept beside its tally, for the figures an audit shows: distinct values, sizes, samples,
//! the lowest and highest values, and how the values spread.

use std::rc::Rc;

use rustc_hash::FxHashMap;

use super::classification::{ValueClassification, build_text_format_id, classify_trimmed_value, is_definite_null_value};
use super::column_profile::{ColumnProfile, ColumnReading, ValueDistribution};
use super::numeric::UnitsId;
use super::temporal::swap_day_and_month_parts;
use super::text_formats::{TEXT_FORMAT_IDS, TextFormatId, is_text_format_value};
use super::{DataTypeId, DateOrderId, DecimalSeparatorId, FormatId, TypeKey, is_same_key, trim};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

/// How the user's locale writes numbers and dates, which settles a column whose values prove neither way. The
/// TypeScript asks the browser. Here the caller says, because WebAssembly cannot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColumnLocale {
    pub date_order_id: DateOrderId,
    pub decimal_separator_id: DecimalSeparatorId,
}

/// The type a column's source states, as a database or a schema file does, which the column takes in place of the one
/// its values suggest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeclaredType {
    pub data_subtype_id: Option<&'static str>, // None to take the type's default subtype.
    pub data_type_id: DataTypeId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatIssueId {
    BooleanPairMixed,
    CurrencyMixed,
    DateOrderMixed,
    DateOrderUnproven,
    DecimalSeparatorMixed,
    DecimalSeparatorUnproven,
    DecimalSeparatorWeaklyProven,
    PercentageMixed,
    ScientificNotationMixed,
}

impl FormatIssueId {
    pub fn as_str(self) -> &'static str {
        match self {
            FormatIssueId::BooleanPairMixed => "booleanPairMixed",
            FormatIssueId::CurrencyMixed => "currencyMixed",
            FormatIssueId::DateOrderMixed => "dateOrderMixed",
            FormatIssueId::DateOrderUnproven => "dateOrderUnproven",
            FormatIssueId::DecimalSeparatorMixed => "decimalSeparatorMixed",
            FormatIssueId::DecimalSeparatorUnproven => "decimalSeparatorUnproven",
            FormatIssueId::DecimalSeparatorWeaklyProven => "decimalSeparatorWeaklyProven",
            FormatIssueId::PercentageMixed => "percentageMixed",
            FormatIssueId::ScientificNotationMixed => "scientificNotationMixed",
        }
    }
}

/// What the audit found for one column. A field the TypeScript leaves undefined is None.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnSummary {
    pub blank_value_count: u64,                        // Void values written as an empty quoted value or as only spaces.
    pub data_subtype_id: Option<&'static str>,         // Such as 'integer', 'dateTime', 'plain' or 'email'.
    pub data_type_id: DataTypeId,
    pub date_order_id: Option<DateOrderId>,
    pub date_readings: Option<DateReadings>,           // Only for a column with dates that could be read either way.
    pub decimal_separator_id: Option<DecimalSeparatorId>,
    pub empty_value_count: u64,                        // Records with nothing at all in the column.
    pub format_issue_ids: Option<Vec<FormatIssueId>>,  // None when the column's format was not checked.
    pub inference_counts: Vec<(&'static str, u64)>,    // By type key, in the order each was first counted.
    pub invalid_distinct_value_count: Option<u64>,     // None once the column has more distinct values than are kept.
    pub invalid_frequent_values: Vec<(String, u64)>,   // Most frequent first.
    pub invalid_value_count: Option<u64>,
    pub invalid_values: Vec<(String, &'static str)>,   // A sample of the values that do not fit, each with the type key it was read as.
    pub is_type_declared: bool,                        // The source states the column's type, so it was taken, not inferred.
    pub is_categorical: Option<bool>,                  // None for a text column with too few values to tell.
    pub null_value_count: u64,
    pub null_word_value_count: Option<u64>,            // Only for a text column, which keeps null words as values.
    pub plain_number_value_count: u64,                 // Numbers with no percent sign, which with the units says whether the column needs a column for its units.
    pub numeric_readings: Option<NumericReadings>,     // Only for a column with numbers that could be read with either separator.
    pub valid_formats: Vec<(String, u64)>,
    pub valid_max_decimals: Option<f64>,               // The four ranges of digits are only for a column of numbers.
    pub valid_max_size: Option<f64>,                   // In the units JavaScript measures text in.
    pub valid_max_whole_digits: Option<f64>,
    pub valid_min_decimals: Option<f64>,
    pub valid_min_size: Option<f64>,
    pub valid_min_whole_digits: Option<f64>,
    pub valid_value_count: u64,
    pub unit_counts: Vec<(&'static str, u64)>,         // By unit, in the order each was first counted: a currency as written, such as 'USD' or '€', or '%'.
    pub value_count: u64,                              // Values that are not void, valid or not.
    pub value_distribution: ValueDistribution,
}

/// A column's figures for each date order, so choosing the other one shows its figures with nothing read again.
#[derive(Clone, Debug, PartialEq)]
pub struct DateReadings {
    pub day_first: DateReading,
    pub month_first: DateReading,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DateReading {
    pub valid_formats: Vec<(String, u64)>,
    pub value_distribution: ValueDistribution,
}

/// A column's figures for each decimal separator, so choosing the other one shows its figures with nothing read again.
#[derive(Clone, Debug, PartialEq)]
pub struct NumericReadings {
    pub comma: NumericReading,
    pub point: NumericReading,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumericReading {
    pub data_subtype_id: &'static str,
    pub valid_max_decimals: Option<f64>,
    pub valid_max_whole_digits: Option<f64>,
    pub valid_min_decimals: Option<f64>,
    pub valid_min_whole_digits: Option<f64>,
    pub value_distribution: ValueDistribution,
}

pub struct ColumnTally {
    counts: TallyCounts,
    profile: ColumnProfile,
}

// The key formats are counted under until the column's type is known: the type key of the value, or 'temporal' for a
// date whose day and month the column settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FormatGroup {
    Temporal,
    Type(TypeKey),
}

// Counts by text, in the order each text was first counted.
#[derive(Default)]
struct OrderedCounts {
    entries: Vec<(String, u64)>,
    indexes: FxHashMap<String, usize>,
}

struct AmbiguousNumberFormat {
    count: u64,
    format_id: String,
    separator_id: DecimalSeparatorId,
}

struct CompactTemporalFormat {
    count: u64,
    format: &'static str,
    type_key: TypeKey,
}

struct TextFormatCount {
    match_count: u64,
    miss_count: u64,
    text_format_id: TextFormatId,
}

struct TallyCounts {
    ambiguous_date_format_counts: OrderedCounts, // By month first format, until the column settles the order.
    ambiguous_number_formats: Vec<AmbiguousNumberFormat>, // By format, until the column settles the separator.
    ambiguous_number_format_indexes: FxHashMap<String, usize>,
    ambiguous_separator_ids: Vec<DecimalSeparatorId>, // The separators the ambiguous numbers were written with, kept once the column settles its separator.
    base_numeric_subtype_ids: Vec<&'static str>, // The subtypes of the numbers that read one way only, for the figures of each separator.
    blank_value_count: u64,
    boolean_pair_ids: Vec<&'static str>,
    compact_temporal_formats: Vec<CompactTemporalFormat>, // Whole numbers that read as compact dates, such as '20260101', by format.
    day_first_count: u64,
    decimal_comma_count: u64,
    decimal_point_count: u64,
    format_counts: Vec<(FormatGroup, OrderedCounts)>, // Until the column's type is known, so only its valid values' formats are kept.
    plain_number_format_places: FxHashMap<(TypeKey, u8, u8), (usize, usize)>, // Where each plain number format counted so far is in 'format_counts', by type key and lengths, so its text is written once.
    inference_counts: Vec<(&'static str, u64)>,
    leading_zero_value_count: u64,
    month_first_count: u64,
    null_value_count: u64, // Words such as 'NULL', which are no value in any column. Null words join them once the column is known not to be text.
    null_word_counts: OrderedCounts, // By the value as written. Values only if the column is text.
    percentage_value_count: u64,
    plain_number_value_count: u64, // Numbers with no percent sign.
    scientific_value_count: u64,
    text_format_counts: Vec<TextFormatCount>, // The text subtypes the column could still take.
    unit_counts: Vec<(&'static str, u64)>,    // By unit: a currency as written, such as 'USD' or '€', or '%'.
    value_count: u64,                         // Values that are not void.
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

const MIN_INFERENCE_THRESHOLD: f64 = 0.7; // 70% of a column's values, void ones left out, must fit its type.
const MIN_TEXT_FORMAT_THRESHOLD: f64 = 0.95; // 95% of a column's values, void ones left out, must fit a text subtype.
const MIN_TEXT_FORMAT_MISS_COUNT: u64 = 100; // Values that must fail a text subtype before it is dropped, so a few early typos cannot rule it out.
const MAX_FORMAT_COUNT: usize = 1000; // Formats kept per column, so text such as identifiers cannot fill memory.
const OTHER_FORMATS_ID: &str = "…"; // Counts every value whose format came after the limit.
const CATEGORY_NAME_ENDINGS: [&str; 10] = ["category", "class", "code", "flag", "grade", "group", "level", "state", "status", "type"]; // How a column of categories is often named.
const MIN_CATEGORICAL_VALUE_COUNT: u64 = 20; // Fewer values than this say too little about a column.
const MAX_CATEGORY_DISTINCT_SHARE: f64 = 0.05; // A column of categories has no more distinct values than this share of its values.
const MAX_NAMED_CATEGORY_DISTINCT_SHARE: f64 = 0.2; // The same, for a column named as categories are.
const MAX_ARRAY_INDEX: u64 = 4_294_967_294; // The largest whole number JavaScript treats as a position when it is a key.
const PERCENT_UNIT_ID: &str = "%";

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

impl Default for ColumnTally {
    fn default() -> ColumnTally {
        ColumnTally::new()
    }
}

impl ColumnTally {
    pub fn new() -> ColumnTally {
        ColumnTally {
            counts: TallyCounts {
                ambiguous_date_format_counts: OrderedCounts::default(),
                ambiguous_number_formats: Vec::new(),
                ambiguous_number_format_indexes: FxHashMap::default(),
                ambiguous_separator_ids: Vec::new(),
                base_numeric_subtype_ids: Vec::new(),
                blank_value_count: 0,
                boolean_pair_ids: Vec::new(),
                compact_temporal_formats: Vec::new(),
                day_first_count: 0,
                decimal_comma_count: 0,
                decimal_point_count: 0,
                format_counts: Vec::new(),
                plain_number_format_places: FxHashMap::default(),
                inference_counts: Vec::new(),
                leading_zero_value_count: 0,
                month_first_count: 0,
                null_value_count: 0,
                null_word_counts: OrderedCounts::default(),
                percentage_value_count: 0,
                plain_number_value_count: 0,
                scientific_value_count: 0,
                text_format_counts: TEXT_FORMAT_IDS.iter().map(|&text_format_id| TextFormatCount { match_count: 0, miss_count: 0, text_format_id }).collect(),
                unit_counts: Vec::new(),
                value_count: 0,
            },
            profile: ColumnProfile::new(),
        }
    }

    /// Counts one value of the column. None is a value the record does not have at all, which is counted once the
    /// column is complete, from the number of records. A value counted before takes the classification kept for it,
    /// because classifying is most of the work.
    pub fn tally_value(&mut self, value: Option<&str>) {
        let Some(value) = value else {
            return;
        };
        let trimmed_value = trim(value);
        let counted_value_id = self.profile.find_counted_value(trimmed_value);
        let classification = match counted_value_id {
            Some(counted_value_id) => self.profile.read_classification(counted_value_id),
            None => match classify_trimmed_value(trimmed_value) {
                Some(classification) => self.profile.share_classification(classification),
                None => {
                    if trimmed_value.is_empty() {
                        self.counts.blank_value_count += 1;
                    } else if is_definite_null_value(trimmed_value) {
                        self.counts.null_value_count += 1; // A word such as 'NULL' is no value even in text.
                    } else {
                        self.counts.null_word_counts.increase(value, 1);
                    }
                    return;
                }
            },
        };
        self.profile.profile_value(trimmed_value, &classification, counted_value_id);
        self.counts.tally_classified_value(trimmed_value, &classification, &mut self.profile);
    }

    /// The counts by type key so far, without the numbers whose separator the column has yet to settle, for telling a
    /// header from data before the column is complete.
    pub fn inference_counts(&self) -> &[(&'static str, u64)] {
        &self.counts.inference_counts
    }

    /// Settles how the column reads ambiguous values, then chooses its type. 'label' is the column's name, which can
    /// support its holding categories. 'data_record_count' is how many records the column was read from. 'declared_type'
    /// is the type the column's source states, which is taken in place of the one its values suggest.
    pub fn complete(mut self, locale: ColumnLocale, label: &str, data_record_count: u64, declared_type: Option<DeclaredType>) -> ColumnSummary {
        let mut summary = ColumnSummary {
            blank_value_count: self.counts.blank_value_count,
            data_subtype_id: None,
            data_type_id: DataTypeId::Unknown,
            date_order_id: None,
            date_readings: None,
            decimal_separator_id: None,
            empty_value_count: 0,
            format_issue_ids: None,
            inference_counts: Vec::new(),
            invalid_distinct_value_count: None,
            invalid_frequent_values: Vec::new(),
            invalid_value_count: None,
            invalid_values: Vec::new(),
            is_categorical: None,
            is_type_declared: false,
            null_value_count: 0,
            null_word_value_count: None,
            numeric_readings: None,
            plain_number_value_count: self.counts.plain_number_value_count,
            valid_formats: Vec::new(),
            valid_max_decimals: None,
            valid_max_size: None,
            valid_max_whole_digits: None,
            valid_min_decimals: None,
            valid_min_size: None,
            valid_min_whole_digits: None,
            valid_value_count: 0,
            unit_counts: Vec::new(),
            value_count: 0,
            value_distribution: ValueDistribution::default(),
        };
        let counts = &mut self.counts;
        counts.settle_decimal_separator(&mut summary, locale);
        counts.settle_date_order(&mut summary, locale);
        counts.settle_compact_temporal_values(&mut self.profile);
        let text_format_id = match declared_type {
            Some(declared_type) => counts.apply_declared_type(&mut summary, declared_type),
            None => counts.apply_column_type(&mut summary, &self.profile),
        };
        if matches!(summary.data_type_id, DataTypeId::Boolean | DataTypeId::Numeric | DataTypeId::Temporal) {
            summary.format_issue_ids.get_or_insert_with(Vec::new); // Checked and clear, unlike a column whose format was not checked.
        }
        if summary.data_type_id == DataTypeId::String {
            counts.add_null_words(&mut summary, &mut self.profile);
        } else {
            counts.null_value_count += counts.null_word_counts.total();
        }
        summary.valid_formats = counts.settle_formats(summary.data_type_id);
        summary.inference_counts = std::mem::take(&mut counts.inference_counts);
        summary.valid_value_count = counts.value_count - summary.invalid_value_count.unwrap_or(0);
        summary.null_value_count = counts.null_value_count;
        summary.unit_counts = std::mem::take(&mut counts.unit_counts);
        summary.value_count = counts.value_count;
        // Whatever is left has no value in the item, including records too short to reach the column.
        summary.empty_value_count = data_record_count.saturating_sub(counts.value_count + counts.blank_value_count + counts.null_value_count);

        let reading = ColumnReading {
            data_subtype_id: summary.data_subtype_id,
            data_type_id: summary.data_type_id,
            date_order_id: summary.date_order_id,
            decimal_separator_id: summary.decimal_separator_id,
            text_format_id,
        };
        let profile_summary = self.profile.complete(reading);
        summary.invalid_distinct_value_count = profile_summary.invalid_distinct_value_count;
        summary.invalid_frequent_values = profile_summary.invalid_frequent_values;
        summary.invalid_values = profile_summary.invalid_values;
        summary.valid_max_size = profile_summary.size_range.max;
        summary.valid_min_size = profile_summary.size_range.min;
        summary.value_distribution = profile_summary.value_distribution;
        if let Some(numeric_range) = profile_summary.numeric_range {
            summary.valid_max_decimals = numeric_range.decimals.max;
            summary.valid_max_whole_digits = numeric_range.whole_digits.max;
            summary.valid_min_decimals = numeric_range.decimals.min;
            summary.valid_min_whole_digits = numeric_range.whole_digits.min;
        }
        summary.is_categorical = determine_is_categorical(&summary, text_format_id, label);
        if summary.data_type_id == DataTypeId::Numeric && !counts.ambiguous_separator_ids.is_empty() {
            summary.numeric_readings = Some(NumericReadings {
                comma: counts.construct_numeric_reading(&self.profile, reading, DecimalSeparatorId::Comma),
                point: counts.construct_numeric_reading(&self.profile, reading, DecimalSeparatorId::Point),
            });
        }
        if summary.data_type_id == DataTypeId::Temporal && summary.date_order_id.is_some() && !counts.ambiguous_date_format_counts.entries.is_empty() {
            summary.date_readings = Some(DateReadings {
                day_first: counts.construct_date_reading(&self.profile, reading, &summary.valid_formats, DateOrderId::DayFirst),
                month_first: counts.construct_date_reading(&self.profile, reading, &summary.valid_formats, DateOrderId::MonthFirst),
            });
        }
        summary
    }
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Counting

impl TallyCounts {
    fn tally_classified_value(&mut self, trimmed_value: &str, classification: &ValueClassification, profile: &mut ColumnProfile) {
        self.value_count += 1;
        match classification.date_order_id {
            Some(DateOrderId::DayFirst) => self.day_first_count += 1,
            Some(DateOrderId::MonthFirst) => self.month_first_count += 1,
            None => {}
        }
        match classification.decimal_separator_id {
            Some(DecimalSeparatorId::Comma) => self.decimal_comma_count += 1,
            Some(DecimalSeparatorId::Point) => self.decimal_point_count += 1,
            None => {}
        }
        self.count_compact_temporal_value(classification);
        self.tally_value_style(classification);
        self.tally_text_formats(trimmed_value, classification.type_key, profile);

        let type_key = classification.type_key;
        let Some(format_id) = classification.format_id.as_ref() else {
            increase_inference_count(&mut self.inference_counts, type_key.as_str(), 1);
            return;
        };
        if !classification.is_ambiguous {
            increase_inference_count(&mut self.inference_counts, type_key.as_str(), 1);
            self.increase_value_format_count(type_key, format_id);
            return;
        }
        let format_text = format_id.to_text();
        let format_id: &str = &format_text;
        if let Some(separator_id) = classification.ambiguous_separator_id {
            // Whether it is whole or decimal depends on how its column reads its separator.
            match self.ambiguous_number_format_indexes.get(format_id) {
                Some(&index) => self.ambiguous_number_formats[index].count += 1,
                None => {
                    self.ambiguous_number_format_indexes.insert(format_id.to_string(), self.ambiguous_number_formats.len());
                    self.ambiguous_number_formats.push(AmbiguousNumberFormat { count: 1, format_id: format_id.to_string(), separator_id });
                }
            }
        } else {
            increase_inference_count(&mut self.inference_counts, type_key.as_str(), 1);
            self.ambiguous_date_format_counts.increase(format_id, 1);
        }
    }

    // A number with a date is a compact date, such as '20260101'.
    fn count_compact_temporal_value(&mut self, classification: &ValueClassification) {
        let (Some(_), Some(temporal_result)) = (classification.numeric_measure, classification.temporal_result) else {
            return;
        };
        match self.compact_temporal_formats.iter_mut().find(|compact_format| compact_format.format == temporal_result.format) {
            Some(compact_format) => compact_format.count += 1,
            None => self.compact_temporal_formats.push(CompactTemporalFormat { count: 1, format: temporal_result.format, type_key: temporal_result.subtype.type_key() }),
        }
    }

    // How a value is written, for the checks that call a column unclear.
    fn tally_value_style(&mut self, classification: &ValueClassification) {
        if let Some(boolean_pair_id) = classification.boolean_pair_id
            && !self.boolean_pair_ids.contains(&boolean_pair_id)
        {
            self.boolean_pair_ids.push(boolean_pair_id);
        }
        if classification.has_leading_zero {
            self.leading_zero_value_count += 1;
        }
        if classification.is_scientific {
            self.scientific_value_count += 1;
        }
        let is_percentage = classification.units_id == Some(UnitsId::Percentage);
        let unit_id = if is_percentage { Some(PERCENT_UNIT_ID) } else { classification.currency_symbol_id };
        if let Some(unit_id) = unit_id {
            match self.unit_counts.iter_mut().find(|(counted_unit_id, _)| *counted_unit_id == unit_id) {
                Some(entry) => entry.1 += 1,
                None => self.unit_counts.push((unit_id, 1)),
            }
        }
        if is_percentage {
            self.percentage_value_count += 1;
        } else if classification.units_id.is_some() {
            self.plain_number_value_count += 1;
        }
    }

    // A value counts against every text subtype it does not fit. A subtype drops out once too many values have failed
    // it to reach the threshold, so a column of names stops being checked within its first values.
    fn tally_text_formats(&mut self, trimmed_value: &str, type_key: TypeKey, profile: &mut ColumnProfile) {
        if self.text_format_counts.is_empty() {
            return;
        }
        let is_text = type_key == TypeKey::StringPlain;
        let is_number = type_key.data_type() == DataTypeId::Numeric;
        let max_miss_count = self.value_count as f64 * (1.0 - MIN_TEXT_FORMAT_THRESHOLD);
        self.text_format_counts.retain_mut(|counts| {
            let is_checkable = is_text || (is_number && counts.text_format_id.is_digit_format());
            if is_checkable && is_text_format_value(trimmed_value, counts.text_format_id) {
                counts.match_count += 1;
                profile.profile_text_format_value(counts.text_format_id, trimmed_value);
                return true;
            }
            counts.miss_count += 1;
            !(counts.miss_count > MIN_TEXT_FORMAT_MISS_COUNT && counts.miss_count as f64 > max_miss_count)
        });
    }

    fn increase_format_count(&mut self, format_group: FormatGroup, format_id: &str, count: u64) -> (usize, usize) {
        let index = match self.format_counts.iter().position(|(group, _)| *group == format_group) {
            Some(index) => index,
            None => {
                self.format_counts.push((format_group, OrderedCounts::default()));
                self.format_counts.len() - 1
            }
        };
        (index, self.format_counts[index].1.increase_limited(format_id, count))
    }

    // Counts the format of one value. A plain number's format is found by its lengths, and its text is written only the
    // first time the column counts it. Where it was counted stays good, because formats are only ever added, and one
    // that came after the limit is always counted with the others.
    fn increase_value_format_count(&mut self, type_key: TypeKey, format_id: &FormatId) {
        let FormatId::PlainNumber { written_length, fraction_digit_count } = *format_id else {
            self.increase_format_count(FormatGroup::Type(type_key), &format_id.to_text(), 1);
            return;
        };
        let key = (type_key, written_length, fraction_digit_count);
        if let Some(&(group_index, entry_index)) = self.plain_number_format_places.get(&key) {
            self.format_counts[group_index].1.entries[entry_index].1 += 1;
            return;
        }
        let place = self.increase_format_count(FormatGroup::Type(type_key), &format_id.to_text(), 1);
        self.plain_number_format_places.insert(key, place);
    }
}

fn increase_inference_count(inference_counts: &mut Vec<(&'static str, u64)>, type_key: &'static str, count: u64) {
    match inference_counts.iter_mut().find(|(key, _)| is_same_key(key, type_key)) {
        Some(entry) => entry.1 += count,
        None => inference_counts.push((type_key, count)),
    }
}

impl OrderedCounts {
    // Gives where the key is counted, in the order the keys were first counted.
    fn increase(&mut self, key: &str, count: u64) -> usize {
        match self.indexes.get(key) {
            Some(&index) => {
                self.entries[index].1 += count;
                index
            }
            None => {
                self.indexes.insert(key.to_string(), self.entries.len());
                self.entries.push((key.to_string(), count));
                self.entries.len() - 1
            }
        }
    }

    // A format that is new once the limit is reached is counted with the others. Gives where the format is counted.
    fn increase_limited(&mut self, format_id: &str, count: u64) -> usize {
        // Looked up once, because this runs for every value of a file and nearly every one has a format counted before.
        if let Some(&index) = self.indexes.get(format_id) {
            self.entries[index].1 += count;
            return index;
        }
        self.increase(if self.entries.len() >= MAX_FORMAT_COUNT { OTHER_FORMATS_ID } else { format_id }, count)
    }

    fn total(&self) -> u64 {
        self.entries.iter().map(|(_, count)| count).sum()
    }

    // The order JavaScript lists an object's keys in: those that are whole numbers first, lowest first, then the rest in
    // the order they were added. A format such as '999' is such a key, and the order decides which formats are past the
    // limit when formats are counted again.
    fn entries_in_key_order(&self) -> Vec<&(String, u64)> {
        let mut index_entries: Vec<(u64, &(String, u64))> = Vec::new();
        let mut other_entries: Vec<&(String, u64)> = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            match read_array_index(&entry.0) {
                Some(array_index) => index_entries.push((array_index, entry)),
                None => other_entries.push(entry),
            }
        }
        index_entries.sort_by_key(|(array_index, _)| *array_index);
        index_entries.into_iter().map(|(_, entry)| entry).chain(other_entries).collect()
    }
}

// A whole number written with no sign and no leading zero, small enough for JavaScript to treat as a position.
fn read_array_index(key: &str) -> Option<u64> {
    let is_written_as_index = !key.is_empty() && key.len() <= 10 && key.bytes().all(|byte| byte.is_ascii_digit()) && (key.len() == 1 || !key.starts_with('0'));
    if is_written_as_index { key.parse::<u64>().ok().filter(|array_index| *array_index <= MAX_ARRAY_INDEX) } else { None }
}

// ── Settling

impl TallyCounts {
    // The separator most of the column's values prove. With no proof either way, the locale decides. Either a tie or a
    // column that proves both is reported, because some of its values are then being read by a guess.
    fn settle_decimal_separator(&mut self, summary: &mut ColumnSummary, locale: ColumnLocale) {
        let (comma_count, point_count) = (self.decimal_comma_count, self.decimal_point_count);
        let ambiguous_formats = std::mem::take(&mut self.ambiguous_number_formats);
        if comma_count == 0 && point_count == 0 && ambiguous_formats.is_empty() {
            return;
        }
        // Before the ambiguous values are counted.
        for (type_key, _) in &self.inference_counts {
            if let Some(subtype_id) = type_key.strip_prefix("numeric.") {
                self.base_numeric_subtype_ids.push(subtype_id);
            }
        }
        for ambiguous_format in &ambiguous_formats {
            if !self.ambiguous_separator_ids.contains(&ambiguous_format.separator_id) {
                self.ambiguous_separator_ids.push(ambiguous_format.separator_id);
            }
        }

        let decimal_separator_id = match comma_count.cmp(&point_count) {
            std::cmp::Ordering::Greater => DecimalSeparatorId::Comma,
            std::cmp::Ordering::Less => DecimalSeparatorId::Point,
            std::cmp::Ordering::Equal => locale.decimal_separator_id,
        };
        summary.decimal_separator_id = Some(decimal_separator_id);

        // A few proving values can settle many ambiguous ones, so a single typo could change how the rest read.
        let has_no_proof = comma_count == 0 && point_count == 0;
        let ambiguous_value_count: u64 = ambiguous_formats.iter().map(|ambiguous_format| ambiguous_format.count).sum();
        let has_weak_proof = ambiguous_value_count > comma_count.max(point_count);
        if has_no_proof {
            add_format_issue(summary, FormatIssueId::DecimalSeparatorUnproven);
        } else if has_weak_proof {
            add_format_issue(summary, FormatIssueId::DecimalSeparatorWeaklyProven);
        }
        if comma_count > 0 && point_count > 0 {
            add_format_issue(summary, FormatIssueId::DecimalSeparatorMixed);
        }

        // The format is the value as written, so it stays the same whichever way the separator is read.
        for AmbiguousNumberFormat { count, format_id, separator_id } in ambiguous_formats {
            let type_key = if separator_id == decimal_separator_id { TypeKey::NumericDecimal } else { TypeKey::NumericInteger };
            increase_inference_count(&mut self.inference_counts, type_key.as_str(), count);
            self.increase_format_count(FormatGroup::Type(type_key), &format_id, count);
        }
    }

    fn settle_date_order(&mut self, summary: &mut ColumnSummary, locale: ColumnLocale) {
        let (day_first_count, month_first_count) = (self.day_first_count, self.month_first_count);
        if day_first_count == 0 && month_first_count == 0 && self.ambiguous_date_format_counts.entries.is_empty() {
            return;
        }
        let ambiguous_formats = std::mem::take(&mut self.ambiguous_date_format_counts); // Put back once counted, for the figures of each date order.

        let date_order_id = match day_first_count.cmp(&month_first_count) {
            std::cmp::Ordering::Greater => DateOrderId::DayFirst,
            std::cmp::Ordering::Less => DateOrderId::MonthFirst,
            std::cmp::Ordering::Equal => locale.date_order_id,
        };
        summary.date_order_id = Some(date_order_id);

        if day_first_count == 0 && month_first_count == 0 {
            add_format_issue(summary, FormatIssueId::DateOrderUnproven);
        } else if day_first_count > 0 && month_first_count > 0 {
            add_format_issue(summary, FormatIssueId::DateOrderMixed);
        }

        // Only a date can have a day and month to swap.
        for (format_id, count) in ambiguous_formats.entries_in_key_order() {
            if date_order_id == DateOrderId::DayFirst {
                self.increase_format_count(FormatGroup::Temporal, &swap_day_and_month_parts(format_id), *count);
            } else {
                self.increase_format_count(FormatGroup::Temporal, format_id, *count);
            }
        }
        self.ambiguous_date_format_counts = ambiguous_formats;
    }

    // Whole numbers such as '20260101' are read as compact dates only when every value in the column is one, because a
    // column of identifiers or amounts can hold a few numbers that happen to be valid dates. Every value was then
    // counted as a number, so the counts and formats are replaced.
    fn settle_compact_temporal_values(&mut self, profile: &mut ColumnProfile) {
        let compact_value_count: u64 = self.compact_temporal_formats.iter().map(|compact_format| compact_format.count).sum();
        if compact_value_count == 0 || compact_value_count != self.value_count {
            return;
        }
        self.inference_counts.clear();
        self.format_counts.clear();
        self.plain_number_format_places.clear();
        for CompactTemporalFormat { count, format, type_key } in std::mem::take(&mut self.compact_temporal_formats) {
            increase_inference_count(&mut self.inference_counts, type_key.as_str(), count);
            self.increase_format_count(FormatGroup::Type(type_key), format, count);
        }
        profile.settle_compact_temporal_values();
    }

    // A source such as a database states a column's type, so the column takes it however its values read. Values that
    // do not read as that type are invalid, as in an inferred column. Text fits every value. A column with no values
    // still takes the type, because the source says what it holds. Gives the text subtype, when the type is one.
    fn apply_declared_type(&mut self, summary: &mut ColumnSummary, declared_type: DeclaredType) -> Option<TextFormatId> {
        let data_type_id = declared_type.data_type_id;
        let default_subtype_id = match data_type_id {
            DataTypeId::String => Some("plain"),
            DataTypeId::Numeric => Some("integer"),
            DataTypeId::Temporal => Some("dateTime"),
            DataTypeId::Boolean | DataTypeId::Unknown => None,
        };
        summary.data_type_id = data_type_id;
        summary.data_subtype_id = declared_type.data_subtype_id.or(default_subtype_id);
        summary.is_type_declared = true;
        if data_type_id != DataTypeId::Numeric {
            summary.decimal_separator_id = None;
        }
        if data_type_id != DataTypeId::Temporal {
            summary.date_order_id = None;
        }
        if data_type_id == DataTypeId::String {
            summary.format_issue_ids = None;
            summary.invalid_value_count = Some(0);
            return summary.data_subtype_id.and_then(TextFormatId::from_id);
        }
        let fit_count: u64 = self.inference_counts.iter().filter(|(type_key, _)| read_data_type(type_key) == data_type_id).map(|(_, count)| count).sum();
        summary.invalid_value_count = Some(self.value_count - fit_count);
        None
    }

    // A column takes the main type enough of its values have, and the widest subtype present, so every value that fits
    // the main type fits the column. Otherwise it is text, which fits every value, so nothing is lost when it is
    // loaded. A number with a leading zero also makes its column text, because reading '007' as 7 would lose part of an
    // identifier. Gives the text subtype the column took, when it took one.
    fn apply_column_type(&mut self, summary: &mut ColumnSummary, profile: &ColumnProfile) -> Option<TextFormatId> {
        let value_count = self.value_count;
        if value_count == 0 {
            return None; // Every value is void, so the column stays 'unknown'.
        }
        if let Some(text_format_id) = self.select_text_format_id() {
            self.apply_text_format(summary, text_format_id);
            return Some(text_format_id);
        }

        // The first main type with the highest count, in the order each was first counted.
        let mut main_type_counts: Vec<(DataTypeId, u64)> = Vec::with_capacity(4);
        for (type_key, count) in &self.inference_counts {
            let data_type_id = read_data_type(type_key);
            match main_type_counts.iter_mut().find(|(main_type_id, _)| *main_type_id == data_type_id) {
                Some(entry) => entry.1 += count,
                None => main_type_counts.push((data_type_id, *count)),
            }
        }
        let (top_data_type_id, top_count) = main_type_counts.iter().fold((DataTypeId::String, 0), |top, entry| if entry.1 > top.1 { *entry } else { top });

        let is_identifier_column = top_data_type_id == DataTypeId::Numeric && self.leading_zero_value_count > 0;
        if top_data_type_id == DataTypeId::String || is_identifier_column || (top_count as f64) < (value_count as f64 * MIN_INFERENCE_THRESHOLD).ceil() {
            summary.data_type_id = DataTypeId::String;
            summary.data_subtype_id = Some("plain");
            summary.invalid_value_count = Some(0);
            return None;
        }

        summary.data_type_id = top_data_type_id;
        summary.invalid_value_count = Some(value_count - top_count);
        let has_subtype = |subtype_id: &str| self.inference_counts.iter().any(|(type_key, _)| type_key.split_once('.').is_some_and(|(_, type_subtype_id)| type_subtype_id == subtype_id));
        match top_data_type_id {
            DataTypeId::Numeric => {
                self.add_number_format_issues(summary, value_count);
                // The widest subtype present, among every type's subtypes.
                summary.data_subtype_id = Some(if profile.select_separator_numeric_range(summary.decimal_separator_id.unwrap_or(DecimalSeparatorId::Point)).has_fractional_value || has_subtype("decimal") {
                    "decimal"
                } else if has_subtype("bigint") {
                    "bigint"
                } else {
                    "integer"
                });
            }
            DataTypeId::Boolean => {
                if self.boolean_pair_ids.len() > 1 {
                    add_format_issue(summary, FormatIssueId::BooleanPairMixed); // Such as 'true' with 'no', often two sources merged.
                }
            }
            // Dates and times share a column by being stored as date-times.
            DataTypeId::Temporal => {
                summary.data_subtype_id = Some(if has_subtype("dateTime") || (has_subtype("date") && has_subtype("time")) {
                    "dateTime"
                } else if has_subtype("date") {
                    "date"
                } else {
                    "time"
                });
            }
            DataTypeId::String | DataTypeId::Unknown => {}
        }
        None
    }

    // Scientific values among mostly plain numbers may be codes such as '12E4'. Several currencies cannot be added up,
    // and percentages beside plain numbers may be on different scales, such as '50%' and '50'.
    fn add_number_format_issues(&self, summary: &mut ColumnSummary, value_count: u64) {
        let has_scientific_minority = self.scientific_value_count > 0 && self.scientific_value_count * 2 < value_count;
        let has_mixed_scale = self.percentage_value_count > 0 && self.plain_number_value_count > 0;
        let currency_count = self.unit_counts.iter().filter(|(unit_id, _)| *unit_id != PERCENT_UNIT_ID).count();
        if has_scientific_minority {
            add_format_issue(summary, FormatIssueId::ScientificNotationMixed);
        }
        if has_mixed_scale {
            add_format_issue(summary, FormatIssueId::PercentageMixed);
        }
        if currency_count > 1 {
            add_format_issue(summary, FormatIssueId::CurrencyMixed);
        }
    }

    // The first text subtype, in order of preference, that enough of the column's values fit.
    fn select_text_format_id(&self) -> Option<TextFormatId> {
        let min_match_count = (self.value_count as f64 * MIN_TEXT_FORMAT_THRESHOLD).ceil();
        self.text_format_counts.iter().find(|counts| counts.match_count as f64 >= min_match_count).map(|counts| counts.text_format_id)
    }

    // A column whose values nearly all fit a text subtype is text of that subtype, whatever type its values read as one
    // by one, because a card number or an ISBN written as digits is not a quantity. The values that do not fit are
    // counted as plain text and are invalid.
    fn apply_text_format(&mut self, summary: &mut ColumnSummary, text_format_id: TextFormatId) {
        let match_count = self.text_format_counts.iter().find(|counts| counts.text_format_id == text_format_id).map_or(0, |counts| counts.match_count);
        let miss_count = self.value_count - match_count;
        summary.data_type_id = DataTypeId::String;
        summary.data_subtype_id = Some(text_format_id.as_str());
        summary.date_order_id = None;
        summary.decimal_separator_id = None;
        summary.format_issue_ids = None;
        summary.invalid_value_count = Some(miss_count);
        self.inference_counts.clear();
        self.inference_counts.push((text_format_id.type_key(), match_count));
        if miss_count > 0 {
            self.inference_counts.push((TypeKey::StringPlain.as_str(), miss_count));
        }
    }

    // A null word means no value only in a number, date or boolean column. In a text column it is data, such as 'NA'
    // for Namibia, so it is counted as a value once the column is known to be text. Their count is kept, so the user
    // can choose to read them as no value without the item being audited again.
    fn add_null_words(&mut self, summary: &mut ColumnSummary, profile: &mut ColumnProfile) {
        let null_word_counts = std::mem::take(&mut self.null_word_counts);
        summary.null_word_value_count = Some(null_word_counts.total());
        let classification = Rc::new(construct_null_word_classification());
        for (value, count) in &null_word_counts.entries {
            let trimmed_value = trim(value);
            for _ in 0..*count {
                let counted_value_id = profile.find_counted_value(trimmed_value);
                profile.profile_value(trimmed_value, &classification, counted_value_id);
            }
            let format_id = build_text_format_id(trimmed_value);
            self.value_count += count;
            increase_inference_count(&mut self.inference_counts, TypeKey::StringPlain.as_str(), *count);
            if let Some(format_id) = &format_id {
                self.increase_format_count(FormatGroup::Type(TypeKey::StringPlain), format_id, *count);
            }
        }
    }

    // Only the formats of values of the column's type, because an invalid value's format is not one the column uses. A
    // text column takes every value, so it keeps every format.
    fn settle_formats(&mut self, data_type_id: DataTypeId) -> Vec<(String, u64)> {
        let mut valid_formats = OrderedCounts::default();
        for (format_group, formats) in &self.format_counts {
            let format_data_type_id = match format_group {
                FormatGroup::Temporal => DataTypeId::Temporal,
                FormatGroup::Type(type_key) => type_key.data_type(),
            };
            if data_type_id != DataTypeId::String && format_data_type_id != data_type_id {
                continue;
            }
            for (format_id, count) in formats.entries_in_key_order() {
                valid_formats.increase_limited(format_id, *count);
            }
        }
        valid_formats.entries
    }

    // The figures for one decimal separator, as completing the column with it would set them. Its ambiguous values
    // read as decimals when they were written with it.
    fn construct_numeric_reading(&self, profile: &ColumnProfile, reading: ColumnReading, decimal_separator_id: DecimalSeparatorId) -> NumericReading {
        let has_subtype = |subtype_id: &str| self.base_numeric_subtype_ids.contains(&subtype_id);
        let numeric_range = profile.select_separator_numeric_range(decimal_separator_id);
        let data_subtype_id = if numeric_range.has_fractional_value || has_subtype("decimal") || self.ambiguous_separator_ids.contains(&decimal_separator_id) {
            "decimal"
        } else if has_subtype("bigint") {
            "bigint"
        } else {
            "integer"
        };
        NumericReading {
            data_subtype_id,
            valid_max_decimals: numeric_range.decimals.max,
            valid_max_whole_digits: numeric_range.whole_digits.max,
            valid_min_decimals: numeric_range.decimals.min,
            valid_min_whole_digits: numeric_range.whole_digits.min,
            value_distribution: profile.construct_value_distribution(ColumnReading { data_subtype_id: Some(data_subtype_id), decimal_separator_id: Some(decimal_separator_id), ..reading }),
        }
    }

    // The figures for one date order. The formats of the dates that could be read either way are moved to the order
    // given, because the audit counted them in the order it settled on.
    fn construct_date_reading(&self, profile: &ColumnProfile, reading: ColumnReading, valid_formats: &[(String, u64)], date_order_id: DateOrderId) -> DateReading {
        let order_format_id = |format_id: &str, order_id: Option<DateOrderId>| if order_id == Some(DateOrderId::DayFirst) { swap_day_and_month_parts(format_id) } else { format_id.to_string() };
        let mut formats = valid_formats.to_vec();
        for (format_id, count) in self.ambiguous_date_format_counts.entries_in_key_order() {
            let settled_format_id = order_format_id(format_id, reading.date_order_id);
            let ordered_format_id = order_format_id(format_id, Some(date_order_id));
            let Some(settled_index) = formats.iter().position(|(valid_format_id, _)| *valid_format_id == settled_format_id) else {
                continue; // A format past the limit is counted with the others.
            };
            if settled_format_id == ordered_format_id {
                continue;
            }
            if formats[settled_index].1 > *count {
                formats[settled_index].1 -= count;
            } else {
                formats.remove(settled_index);
            }
            match formats.iter_mut().find(|(valid_format_id, _)| *valid_format_id == ordered_format_id) {
                Some(entry) => entry.1 += count,
                None => formats.push((ordered_format_id, *count)),
            }
        }
        DateReading { valid_formats: formats, value_distribution: profile.construct_value_distribution(ColumnReading { date_order_id: Some(date_order_id), ..reading }) }
    }
}

// The main type of a type key, such as 'numeric' for 'numeric.integer'.
fn read_data_type(type_key: &str) -> DataTypeId {
    match type_key.split('.').next() {
        Some("boolean") => DataTypeId::Boolean,
        Some("numeric") => DataTypeId::Numeric,
        Some("temporal") => DataTypeId::Temporal,
        _ => DataTypeId::String,
    }
}

fn add_format_issue(summary: &mut ColumnSummary, format_issue_id: FormatIssueId) {
    summary.format_issue_ids.get_or_insert_with(Vec::new).push(format_issue_id);
}

// A null word read as text, for keeping it in a text column.
fn construct_null_word_classification() -> ValueClassification {
    ValueClassification {
        ambiguous_separator_id: None,
        boolean_pair_id: None,
        currency_symbol_id: None,
        date_order_id: None,
        decimal_separator_id: None,
        format_id: None,
        has_leading_zero: false,
        is_ambiguous: false,
        is_scientific: false,
        numeric_measure: None,
        temporal_result: None,
        type_key: TypeKey::StringPlain,
        units_id: None,
    }
}

// A column of categories is text that stands for one of a small set of things, not free text or a measurement: a
// status, a department, a country. It shows in one of two ways. Its values come from a known list of codes, such as
// country codes. Or it has few distinct values for its many records. A name such as 'status' or 'type' supports the
// second, by allowing more distinct values, but is never enough alone, because a column can be named anything. The
// answer is a guess the values support, never a proof. It is None for a text column with too few values to say
// anything either way, so the caller can tell "not shown to be categories" from "not enough to tell".
fn determine_is_categorical(summary: &ColumnSummary, text_format_id: Option<TextFormatId>, label: &str) -> Option<bool> {
    if summary.data_type_id != DataTypeId::String {
        return Some(false);
    }
    if text_format_id.is_some_and(TextFormatId::is_code_format) {
        return Some(true);
    }
    if summary.valid_value_count < MIN_CATEGORICAL_VALUE_COUNT {
        return None;
    }
    let distinct_count = summary.value_distribution.valid_distinct_value_count;
    if distinct_count < 2 || text_format_id.is_some() {
        return Some(false);
    }
    let max_distinct_share = if is_category_name(label) { MAX_NAMED_CATEGORY_DISTINCT_SHARE } else { MAX_CATEGORY_DISTINCT_SHARE };
    Some(distinct_count as f64 <= summary.valid_value_count as f64 * max_distinct_share)
}

// Whether a name ends as a column of categories is often named, whatever its case. JavaScript's pattern also takes the
// long s for an 's', so it is taken for one here.
fn is_category_name(label: &str) -> bool {
    let folded_label: String = label.chars().map(|character| if character == '\u{17F}' { 's' } else { character.to_ascii_lowercase() }).collect();
    CATEGORY_NAME_ENDINGS.iter().any(|ending| folded_label.ends_with(ending))
}
