//! The figures an audit shows for a column beside its type, as `columnProfile.ts` keeps them: how many of each distinct
//! value, the sizes of the values, samples, the lowest and highest values, and how the values spread. A column can
//! hold more distinct values than can be kept, so past a limit the counts become estimates, and which values are kept
//! follows the TypeScript rule for rule, so that both report the same figures.

use std::collections::HashMap;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use super::classification::{ValueClassification, classify_value};
use super::distinct_sketch::{DistinctSketch, estimate_distinct_count};
use super::javascript::{code_points_by_place, compare_text, number_to_string, pow10, round, to_iso_string};
use super::numeric::{NumericMeasure, NumericValue, measure_numeric_value};
use super::temporal::{TemporalResult, TemporalSubtype, read_compact_temporal_value, read_day_first_temporal_value};
use super::text_formats::{TextFormatId, is_text_format_value};
use super::value_distribution::{BinOutliers, DAY_MILLISECONDS, SortValue, ValueEdges, ValueHistogram, ValueSample, list_histogram_bins, merge_value_edges, merge_value_histograms};
use super::{DataTypeId, DateOrderId, DecimalSeparatorId, is_same_key, utf16_length};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

pub(super) struct ColumnProfile {
    counted_values: Vec<CountedValue>, // Every value kept so far. One that is dropped stays here, so a value found as it is dropped can still be counted.
    distinct_sketches: Vec<(&'static str, DistinctSketch)>, // By type key, past the limit, for an estimate of the distinct values that fit the column's type once it is known.
    first_numbers: [Option<f64>; 2], // The first number each separator read, which sets how fine its histogram starts.
    found_value_count: u64,          // Past the limit, how many of the values looked up since the last check had been kept.
    full_sample_type_keys: Vec<&'static str>, // The type keys with all the samples they take, so their later values are not checked against the samples.
    has_too_many_values: bool, // Set once the column passes the limit, from when its distinct values are also estimated and its lookups checked.
    has_unkept_value: bool, // Set once a value is not kept, or kept values are dropped. The counts are then partial, so they are reported as estimates.
    is_adding_values: bool, // Cleared once the column is found to repeat too few values for keeping more of them to pay. The values that stand out are still kept.
    is_keeping_values: bool, // Cleared once no value is kept any longer.
    kept_value_lengths: u32, // A bit for each length the kept values have, once no more are added, with every length of 31 or more under the last bit.
    looked_up_value_count: u64, // Past the limit, how many values have been looked up since the last check.
    numeric_ranges: [NumericRange; 2], // By separator, of the numbers that read two ways, until the column settles its decimal separator.
    prior_counted_value: Option<CountedValue>, // How the value in 'prior_value' reads.
    prior_value: String,                       // The last value that was not kept, which the next value is compared with.
    profiled_value_count: u64,
    reading_samples: [ValueSample; 4], // The samples of the two date orders, then of the two decimal separators, which each reading of dates and numbers adds its values to.
    repeated_type_keys: Vec<&'static str>, // The type keys of values seen twice, so the valid values are known not to be unique even after the counts are dropped.
    samples: Vec<(&'static str, Vec<String>)>, // By type key.
    shared_numeric_range: NumericRange,        // Of the numbers that read one way only.
    spare_classification: Option<Rc<ValueClassification>>, // The storage of the classification last let go, for the next value's.
    size_ranges: Vec<(&'static str, ValueRange)>, // By type key, so only the sizes of values that fit the column's type are kept.
    text_format_size_ranges: Vec<(TextFormatId, ValueRange)>, // By text subtype, of the values written its way, because a column of emails, say, has no type key of its own.
    value_indexes: FxHashMap<Box<str>, usize>, // Where each kept value is in 'counted_values', by the value, or by its hash when it is long.
    value_readings: [Option<ValueReading>; 8], // Kept for every value, however many there are, so they are exact past the limit too.
}

/// A value found by `find_counted_value`: one of those kept, or the last one that was not.
#[derive(Clone, Copy)]
pub(super) enum CountedValueId {
    Kept(usize),
    Prior,
}

// A distinct value of a column. How it was classified and read is kept, so a value seen again is not classified or read
// again, which is most of an audit's work.
struct CountedValue {
    classification: Rc<ValueClassification>,
    count: u64,
    reading_values: Option<Vec<ReadingValue>>, // None until the value is seen again.
    type_key: &'static str, // The type key the value was read as, so its count can be put with the valid or invalid values. A column of compact dates changes it from number to date.
}

// The ways a value is read: as text, as a number with each decimal separator, as a date in each order, or as a time. A
// column settles on one, and only then are its edges and ranges known, so each reading keeps its own until then. Most
// numbers and dates read the same whichever the separator or order, so those are counted once, under 'Number' and
// 'Date', and only a value that reads two ways is counted under each of its readings. A reading's figures are the two
// joined, once the column is complete.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ValueReadingId {
    Date,
    DateDayFirst,
    DateMonthFirst,
    Number,
    NumberComma,
    NumberPoint,
    Text,
    Time,
}

#[derive(Clone)]
struct ValueReading {
    edges: ValueEdges,
    histogram: ValueHistogram, // Empty for text, which has no spread to divide.
}

// A value as one reading has it.
#[derive(Clone, Copy)]
struct ReadingValue {
    listed_value: ListedValue,
    reading_id: ValueReadingId,
}

// What a value is listed as among the lowest and highest: the text itself, a number, or a time in milliseconds.
#[derive(Clone, Copy)]
enum ListedValue {
    Milliseconds(f64),
    Number(NumericValue),
    Text,
}

#[derive(Clone, Copy, Default)]
pub(super) struct NumericRange {
    pub(super) decimals: ValueRange,
    pub(super) has_fractional_value: bool, // A value with no decimal mark can still have a fraction, as '123,456e-1' does when its comma is a thousands separator.
    pub(super) whole_digits: ValueRange,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ValueRange {
    pub(super) max: Option<f64>,
    pub(super) min: Option<f64>,
}

/// How the column reads its values, which decides which of them fit it and how each is listed.
#[derive(Clone, Copy)]
pub(super) struct ColumnReading {
    pub(super) data_subtype_id: Option<&'static str>,
    pub(super) data_type_id: DataTypeId,
    pub(super) date_order_id: Option<DateOrderId>,
    pub(super) decimal_separator_id: Option<DecimalSeparatorId>,
    pub(super) text_format_id: Option<TextFormatId>,
}

/// How many of each valid value a column holds, and how they spread from lowest to highest. A number or date can read
/// differently with each decimal separator or date order, such as '1,5' as 1.5 or 15, so each reading has its own. A
/// field the TypeScript leaves undefined is None.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ValueDistribution {
    pub valid_counts_are_estimated: bool, // The column holds more distinct values than are counted exactly.
    pub valid_distinct_value_count: u64,
    pub valid_frequent_values: Vec<(String, u64)>, // Most frequent first.
    pub valid_highest_values: Option<Vec<(String, u64)>>, // Highest first.
    pub valid_is_unique: Option<bool>,
    pub valid_least_frequent_values: Vec<(String, u64)>, // Least frequent first.
    pub valid_lowest_values: Option<Vec<(String, u64)>>, // Lowest first.
    pub valid_single_value_count: Option<u64>,
    pub valid_value_bin_outliers: Option<BinOutliers>,
    pub valid_value_bins: Option<Vec<ValueBin>>,
    pub valid_value_bins_are_log_scale: bool,
}

/// One range of a column's values, and how many valid values fall in it.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueBin {
    pub count: u64,
    pub lower_value: String, // Where the range starts: a number, or an ISO date, date-time or time.
    pub upper_value: String, // Where the range ends, and the next one starts.
}

/// What completing a profile adds to its column.
pub(super) struct ProfileSummary {
    pub(super) invalid_distinct_value_count: Option<u64>,
    pub(super) invalid_frequent_values: Vec<(String, u64)>,
    pub(super) invalid_values: Vec<(String, &'static str)>,
    pub(super) numeric_range: Option<NumericRange>,
    pub(super) size_range: ValueRange,
    pub(super) value_distribution: ValueDistribution,
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

const LISTED_VALUE_COUNT: usize = 10; // Values in each of the most and least frequent lists.
const MAX_COUNTED_VALUE_COUNT: usize = 1000; // Distinct values past which a column checks whether keeping its values still pays, and starts its estimate of them.
const MAX_KEPT_VALUE_COUNT: usize = 4000; // Distinct values kept per column, so an audit never holds a whole column in memory. A column with no more than this has exact counts.
const KEPT_VALUE_CHECK_COUNT: u64 = 8192; // Lookups past the limit between checks of how many found a value.
const MIN_FREQUENT_VALUE_SHARE: f64 = 0.01; // The share of a column's values one value must be to stand out in a column that hardly repeats.
const MAX_LENGTH_BIT: usize = 31;
const MIN_FOUND_VALUE_SHARE: f64 = 0.25; // The share of lookups that must find a value for keeping values to pay.
const MAX_COUNTED_VALUE_SIZE: usize = 100; // Longer values are counted by a hash rather than kept, for the same reason.
const HASHED_VALUE_KEY_MARK: char = '\u{0}'; // Starts the key of a value counted by its hash, which no written value starts with.
const SAMPLE_VALUE_COUNT: usize = 5; // Values kept for each type key.
const DAY_FIRST_SAMPLE: usize = 0;
const MONTH_FIRST_SAMPLE: usize = 1;
const COMMA_SAMPLE: usize = 2;
const POINT_SAMPLE: usize = 3;
const DECIMAL_SEPARATOR_IDS: [DecimalSeparatorId; 2] = [DecimalSeparatorId::Comma, DecimalSeparatorId::Point];

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

impl ColumnProfile {
    pub(super) fn new() -> ColumnProfile {
        ColumnProfile {
            counted_values: Vec::new(),
            distinct_sketches: Vec::new(),
            first_numbers: [None; 2],
            found_value_count: 0,
            full_sample_type_keys: Vec::new(),
            has_too_many_values: false,
            has_unkept_value: false,
            is_adding_values: true,
            is_keeping_values: true,
            kept_value_lengths: 0,
            looked_up_value_count: 0,
            numeric_ranges: [NumericRange::default(); 2],
            prior_counted_value: None,
            prior_value: String::new(),
            profiled_value_count: 0,
            reading_samples: [ValueSample::new(), ValueSample::new(), ValueSample::new(), ValueSample::new()],
            repeated_type_keys: Vec::new(),
            samples: Vec::new(),
            shared_numeric_range: NumericRange::default(),
            spare_classification: None,
            size_ranges: Vec::new(),
            text_format_size_ranges: Vec::new(),
            value_indexes: FxHashMap::default(),
            value_readings: [const { None }; 8],
        }
    }

    /// A long value is never found, because it is counted by its hash, and two long values with the same hash would
    /// then share a classification. Past the limit the values kept still save a repeated value from being classified
    /// again, but in a column whose values hardly repeat every lookup is wasted, so the lookups are checked now and
    /// then and the values dropped when too few are found.
    pub(super) fn find_counted_value(&mut self, trimmed_value: &str) -> Option<CountedValueId> {
        if self.prior_counted_value.is_some() && trimmed_value == self.prior_value {
            return Some(CountedValueId::Prior);
        }
        // A value's length is never more than its bytes, so most values are known to be short enough without counting it.
        if !self.is_keeping_values || (trimmed_value.len() > MAX_COUNTED_VALUE_SIZE && utf16_length(trimmed_value) > MAX_COUNTED_VALUE_SIZE) {
            return None;
        }
        // Once only the values that stand out are kept, a value of another length than any of them is not looked up.
        if !self.is_adding_values && self.kept_value_lengths & (1 << utf16_length(trimmed_value).min(MAX_LENGTH_BIT)) == 0 {
            return None;
        }
        let counted_value_id = self.value_indexes.get(trimmed_value).map(|index| CountedValueId::Kept(*index));
        if !self.has_too_many_values {
            return counted_value_id;
        }

        self.looked_up_value_count += 1;
        if counted_value_id.is_some() {
            self.found_value_count += 1;
        }
        if self.looked_up_value_count >= KEPT_VALUE_CHECK_COUNT {
            if (self.found_value_count as f64) < self.looked_up_value_count as f64 * MIN_FOUND_VALUE_SHARE {
                self.drop_rare_values();
            }
            self.found_value_count = 0;
            self.looked_up_value_count = 0;
        }
        counted_value_id
    }

    /// A classification as a column holds one, which several of its parts can share. Most values are let go as soon as
    /// the next is read, so the storage of the one let go is used again, which saves setting some aside for every value.
    pub(super) fn share_classification(&mut self, classification: ValueClassification) -> Rc<ValueClassification> {
        if let Some(mut spare_classification) = self.spare_classification.take()
            && let Some(spare) = Rc::get_mut(&mut spare_classification)
        {
            *spare = classification;
            return spare_classification;
        }
        Rc::new(classification)
    }

    /// How a found value was classified, so that it is not classified again.
    pub(super) fn read_classification(&self, counted_value_id: CountedValueId) -> Rc<ValueClassification> {
        Rc::clone(&self.counted_value(counted_value_id).classification)
    }

    /// A value counted before already has its size and sample kept, and its numeric ranges cover it, so only its
    /// count, edges and histograms change. How it reads is kept the first time it is seen again, not when it is first
    /// counted, because most values of a column that hardly repeats are never seen again.
    pub(super) fn profile_value(&mut self, trimmed_value: &str, classification: &Rc<ValueClassification>, counted_value_id: Option<CountedValueId>) {
        self.profiled_value_count += 1;
        if let Some(counted_value_id) = counted_value_id {
            let counted_value = self.counted_value_mut(counted_value_id);
            counted_value.count += 1;
            let type_key = counted_value.type_key;
            let counted_classification = Rc::clone(&counted_value.classification);
            let reading_values = counted_value.reading_values.take();
            if !self.repeated_type_keys.iter().any(|key| is_same_key(key, type_key)) {
                self.repeated_type_keys.push(type_key);
            }
            let reading_values = match reading_values {
                Some(reading_values) => {
                    for reading_value in &reading_values {
                        self.add_to_reading(*reading_value, trimmed_value);
                    }
                    reading_values
                }
                None => {
                    let mut reading_values = Vec::with_capacity(3);
                    self.add_value_readings(Some(&mut reading_values), trimmed_value, &counted_classification);
                    reading_values
                }
            };
            self.counted_value_mut(counted_value_id).reading_values = Some(reading_values);
            return;
        }
        let type_key = classification.type_key.as_str();
        extend_range(establish_range(&mut self.size_ranges, type_key), utf16_length(trimmed_value) as f64);
        self.sample_value(trimmed_value, type_key);
        self.add_value_readings(None, trimmed_value, classification);
        if self.is_keeping_values && self.is_adding_values && self.value_indexes.len() < MAX_KEPT_VALUE_COUNT {
            self.count_value(trimmed_value, classification);
        } else {
            self.has_unkept_value = true;
            self.keep_prior_value(trimmed_value, classification);
        }
        if self.has_too_many_values {
            self.add_distinct_value(trimmed_value, classification); // A value seen again was added when it was first seen.
        }
    }

    /// Counts a value written the way of a text subtype, such as an email address.
    pub(super) fn profile_text_format_value(&mut self, text_format_id: TextFormatId, trimmed_value: &str) {
        let index = match self.text_format_size_ranges.iter().position(|(id, _)| *id == text_format_id) {
            Some(index) => index,
            None => {
                self.text_format_size_ranges.push((text_format_id, ValueRange::default()));
                self.text_format_size_ranges.len() - 1
            }
        };
        extend_range(&mut self.text_format_size_ranges[index].1, utf16_length(trimmed_value) as f64);
    }

    /// Every value in the column is a compact date, such as '20260101', but each was read as a number, so the samples
    /// and the kept values are counted as dates instead.
    pub(super) fn settle_compact_temporal_values(&mut self) {
        let read_type_key = |value: &str| read_compact_temporal_value(value).map_or(TemporalSubtype::Date, |temporal_result| temporal_result.subtype).type_key().as_str();
        let sample_values: Vec<String> = std::mem::take(&mut self.samples).into_iter().flat_map(|(_, type_samples)| type_samples).collect();
        self.full_sample_type_keys.clear();
        for sample_value in sample_values {
            let type_key = read_type_key(&sample_value);
            let type_samples = establish_samples(&mut self.samples, type_key);
            if !type_samples.contains(&sample_value) {
                type_samples.push(sample_value);
            }
        }
        for (value, index) in &self.value_indexes {
            self.counted_values[*index].type_key = read_type_key(value);
        }
    }

    pub(super) fn complete(&mut self, reading: ColumnReading) -> ProfileSummary {
        let (invalid_distinct_value_count, invalid_frequent_values) = self.complete_invalid_value_counts(reading);
        ProfileSummary {
            invalid_distinct_value_count,
            invalid_frequent_values,
            invalid_values: self.complete_samples(reading),
            numeric_range: (reading.data_type_id == DataTypeId::Numeric).then(|| self.select_numeric_range(reading)),
            size_range: self.select_valid_size_range(reading),
            value_distribution: self.construct_value_distribution(reading),
        }
    }

    pub(super) fn select_numeric_range(&self, reading: ColumnReading) -> NumericRange {
        self.select_separator_numeric_range(reading.decimal_separator_id.unwrap_or(DecimalSeparatorId::Point))
    }

    /// The range of the numbers as one separator reads them: those that read one way only, and those only it reads its
    /// way.
    pub(super) fn select_separator_numeric_range(&self, decimal_separator_id: DecimalSeparatorId) -> NumericRange {
        let mut numeric_range = NumericRange::default();
        for range in [self.shared_numeric_range, self.numeric_ranges[separator_index(decimal_separator_id)]] {
            join_range(&mut numeric_range.decimals, range.decimals);
            join_range(&mut numeric_range.whole_digits, range.whole_digits);
            numeric_range.has_fractional_value |= range.has_fractional_value;
        }
        numeric_range
    }

    /// How the valid values spread, as the column reads them with its decimal separator or date order. The figures for
    /// a reading the user can choose are built the same way, so choosing it shows them without the item being read
    /// again.
    pub(super) fn construct_value_distribution(&self, reading: ColumnReading) -> ValueDistribution {
        let mut value_distribution = self.construct_valid_value_counts(reading);
        self.add_value_range(&mut value_distribution, reading);
        let has_repeated_edge_value =
            [&value_distribution.valid_lowest_values, &value_distribution.valid_highest_values].into_iter().flatten().flatten().any(|(_, count)| *count > 1);
        if has_repeated_edge_value && self.has_unkept_value {
            value_distribution.valid_is_unique = Some(false); // With partial counts, a repeat at either end still proves the valid values are not unique.
        }
        value_distribution
    }
}

/// The most frequent values, then the least frequent of the rest, so the two lists never share a value. Values with the
/// same count are taken in sort order, so an audit picks the same ones every time.
pub(super) fn select_listed_values(mut counts: Vec<(String, u64)>) -> (Vec<(String, u64)>, Vec<(String, u64)>) {
    counts.sort_by(|(left_value, left_count), (right_value, right_count)| right_count.cmp(left_count).then_with(|| compare_text(left_value, right_value)));
    let mut least_frequent_values = counts.split_off(counts.len().min(LISTED_VALUE_COUNT));
    least_frequent_values.sort_by(|(left_value, left_count), (right_value, right_count)| left_count.cmp(right_count).then_with(|| compare_text(left_value, right_value)));
    least_frequent_values.truncate(LISTED_VALUE_COUNT);
    (counts, least_frequent_values)
}

/// A time as an audit lists it: a date alone for a column of dates, a time of day for a column of times, and otherwise
/// both. None where JavaScript's dates cannot hold the time.
pub(super) fn format_temporal_value(milliseconds: f64, data_subtype_id: Option<&str>) -> Option<String> {
    let iso_text = to_iso_string(milliseconds)?;
    Some(match data_subtype_id {
        Some("date") => iso_text[..10].to_string(),
        Some("time") => iso_text.get(11..23).unwrap_or("").to_string(),
        _ => iso_text,
    })
}

/// Plain text fits every value, so any type key fits a text column. Any other type fits the values read as that type.
pub(super) fn is_fit_type_key(type_key: &str, data_type_id: DataTypeId) -> bool {
    data_type_id == DataTypeId::String || type_key.strip_prefix(data_type_id.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Keeping Values

impl ColumnProfile {
    fn counted_value(&self, counted_value_id: CountedValueId) -> &CountedValue {
        match counted_value_id {
            CountedValueId::Kept(index) => &self.counted_values[index],
            CountedValueId::Prior => self.prior_counted_value.as_ref().expect("A prior value is only found once one is kept."),
        }
    }

    fn counted_value_mut(&mut self, counted_value_id: CountedValueId) -> &mut CountedValue {
        match counted_value_id {
            CountedValueId::Kept(index) => &mut self.counted_values[index],
            CountedValueId::Prior => self.prior_counted_value.as_mut().expect("A prior value is only found once one is kept."),
        }
    }

    // The column repeats too few of its values for keeping more to pay, but a few may still stand out, such as a zero
    // that is a tenth of an otherwise varied column. Those are kept, so they can be listed as its most frequent, and
    // the rest are dropped. When none stands out the column keeps nothing and looks nothing up.
    fn drop_rare_values(&mut self) {
        let min_count = (self.profiled_value_count as f64 * MIN_FREQUENT_VALUE_SHARE).max(2.0);
        let counted_values = &self.counted_values;
        self.value_indexes.retain(|_, index| counted_values[*index].count as f64 >= min_count);
        self.has_unkept_value = true;
        self.is_adding_values = false;
        self.is_keeping_values = !self.value_indexes.is_empty();
        self.kept_value_lengths = self.value_indexes.keys().fold(0, |lengths, key| lengths | (1 << utf16_length(key).min(MAX_LENGTH_BIT)));
    }

    // A number or date is added by the value it stands for, as the exact counts take it, and anything else by its
    // text. A number too large to be exact is added by its text, because its value as a number would be shared with
    // its neighbours.
    fn add_distinct_value(&mut self, value: &str, classification: &ValueClassification) {
        let type_key = classification.type_key.as_str();
        let index = match self.distinct_sketches.iter().position(|(key, _)| is_same_key(key, type_key)) {
            Some(index) => index,
            None => {
                self.distinct_sketches.push((type_key, DistinctSketch::new()));
                self.distinct_sketches.len() - 1
            }
        };
        let sketch = &mut self.distinct_sketches[index].1;
        match (classification.numeric_measure, classification.temporal_result) {
            (Some(NumericMeasure { numeric_value: NumericValue::Number(number), .. }), _) => sketch.add_number(number),
            (None, Some(temporal_result)) => sketch.add_number(temporal_result.milliseconds),
            _ => sketch.add_text(value),
        }
    }

    // Remembers a value that is not kept until the next one that is not, because a file in order of a column has each
    // of its values many times running, and the column would otherwise classify every one of them.
    fn keep_prior_value(&mut self, trimmed_value: &str, classification: &Rc<ValueClassification>) {
        self.prior_value.clear();
        self.prior_value.push_str(trimmed_value);
        let counted_value = CountedValue { classification: Rc::clone(classification), count: 1, reading_values: None, type_key: classification.type_key.as_str() };
        if let Some(prior_counted_value) = self.prior_counted_value.replace(counted_value) {
            self.spare_classification = Some(prior_counted_value.classification);
        }
    }

    // Only a value that is to be kept and was not found by 'find_counted_value' comes here. A long value can still have
    // been counted, under its hash. Past the limit the column also starts its estimate of the distinct values, in case
    // it comes to hold more values than it keeps.
    fn count_value(&mut self, trimmed_value: &str, classification: &Rc<ValueClassification>) {
        let is_hashed = utf16_length(trimmed_value) > MAX_COUNTED_VALUE_SIZE;
        let key: Box<str> = if is_hashed { format!("{HASHED_VALUE_KEY_MARK}{}", hash_text(trimmed_value)).into() } else { trimmed_value.into() };
        if is_hashed && let Some(&index) = self.value_indexes.get(&key) {
            let hashed_value = &mut self.counted_values[index];
            hashed_value.count += 1;
            let type_key = hashed_value.type_key;
            if !self.repeated_type_keys.iter().any(|key| is_same_key(key, type_key)) {
                self.repeated_type_keys.push(type_key);
            }
            return;
        }
        if !self.has_too_many_values && self.value_indexes.len() >= MAX_COUNTED_VALUE_COUNT {
            self.has_too_many_values = true;
            // The estimate starts with the values counted so far.
            let kept_values: Vec<(Box<str>, Rc<ValueClassification>)> = self.value_indexes.iter().map(|(kept_key, index)| (kept_key.clone(), Rc::clone(&self.counted_values[*index].classification))).collect();
            for (kept_key, kept_classification) in kept_values {
                self.add_distinct_value(&kept_key, &kept_classification);
            }
        }
        self.value_indexes.insert(key, self.counted_values.len());
        self.counted_values.push(CountedValue { classification: Rc::clone(classification), count: 1, reading_values: None, type_key: classification.type_key.as_str() });
    }

    fn sample_value(&mut self, trimmed_value: &str, type_key: &'static str) {
        if self.full_sample_type_keys.iter().any(|key| is_same_key(key, type_key)) {
            return;
        }
        let type_samples = establish_samples(&mut self.samples, type_key);
        if type_samples.len() >= SAMPLE_VALUE_COUNT {
            self.full_sample_type_keys.push(type_key);
        } else if utf16_length(trimmed_value) <= MAX_COUNTED_VALUE_SIZE && !type_samples.iter().any(|sample| sample == trimmed_value) {
            type_samples.push(trimmed_value.to_string());
        }
    }
}

// A 53-bit hash (cyrb53), so two different long values share a key about once in 10^15 pairs.
fn hash_text(text: &str) -> u64 {
    let (mut first, mut second) = (0xDEAD_BEEF_u32, 0x41C6_CE57_u32);
    for code_point in code_points_by_place(text) {
        first = (first ^ code_point).wrapping_mul(2_654_435_761);
        second = (second ^ code_point).wrapping_mul(1_597_334_677);
    }
    first = (first ^ (first >> 16)).wrapping_mul(2_246_822_507) ^ (second ^ (second >> 13)).wrapping_mul(3_266_489_909);
    second = (second ^ (second >> 16)).wrapping_mul(2_246_822_507) ^ (first ^ (first >> 13)).wrapping_mul(3_266_489_909);
    4_294_967_296 * u64::from(2_097_151 & second) + u64::from(first)
}

fn establish_samples<'a>(samples: &'a mut Vec<(&'static str, Vec<String>)>, type_key: &'static str) -> &'a mut Vec<String> {
    let index = match samples.iter().position(|(key, _)| is_same_key(key, type_key)) {
        Some(index) => index,
        None => {
            samples.push((type_key, Vec::with_capacity(SAMPLE_VALUE_COUNT)));
            samples.len() - 1
        }
    };
    &mut samples[index].1
}

fn establish_range<'a>(ranges: &'a mut Vec<(&'static str, ValueRange)>, key: &'static str) -> &'a mut ValueRange {
    let index = match ranges.iter().position(|(range_key, _)| is_same_key(range_key, key)) {
        Some(index) => index,
        None => {
            ranges.push((key, ValueRange::default()));
            ranges.len() - 1
        }
    };
    &mut ranges[index].1
}

fn extend_range(range: &mut ValueRange, value: f64) {
    if range.max.is_none_or(|max| value > max) {
        range.max = Some(value);
    }
    if range.min.is_none_or(|min| value < min) {
        range.min = Some(value);
    }
}

fn join_range(range: &mut ValueRange, other_range: ValueRange) {
    if let Some(min) = other_range.min {
        extend_range(range, min);
    }
    if let Some(max) = other_range.max {
        extend_range(range, max);
    }
}

fn separator_index(decimal_separator_id: DecimalSeparatorId) -> usize {
    if decimal_separator_id == DecimalSeparatorId::Comma { 0 } else { 1 }
}

// ── Readings

impl ValueReadingId {
    fn is_temporal(self) -> bool {
        matches!(self, ValueReadingId::Date | ValueReadingId::DateDayFirst | ValueReadingId::DateMonthFirst | ValueReadingId::Time)
    }

    // The samples a reading adds its values to. Each reading of numbers and dates samples its own values, and a value
    // that reads one way only is sampled by both readings of its kind, so each sample is drawn from every value of its
    // reading in the order they came. Text and times keep their sample with their counts.
    fn sample_indexes(self) -> &'static [usize] {
        match self {
            ValueReadingId::Date => &[DAY_FIRST_SAMPLE, MONTH_FIRST_SAMPLE],
            ValueReadingId::DateDayFirst => &[DAY_FIRST_SAMPLE],
            ValueReadingId::DateMonthFirst => &[MONTH_FIRST_SAMPLE],
            ValueReadingId::Number => &[COMMA_SAMPLE, POINT_SAMPLE],
            ValueReadingId::NumberComma => &[COMMA_SAMPLE],
            ValueReadingId::NumberPoint => &[POINT_SAMPLE],
            ValueReadingId::Text | ValueReadingId::Time => &[],
        }
    }

    // The reading that holds the values this one reads as every reading of its kind does.
    fn shared_reading_id(self) -> Option<ValueReadingId> {
        match self {
            ValueReadingId::DateDayFirst | ValueReadingId::DateMonthFirst => Some(ValueReadingId::Date),
            ValueReadingId::NumberComma | ValueReadingId::NumberPoint => Some(ValueReadingId::Number),
            _ => None,
        }
    }
}

impl ColumnProfile {
    // Adds a value to every reading it has: as text, then as a number or a date. Fills 'reading_values' when it is
    // given, so the value adds to the same readings when it is seen again.
    fn add_value_readings(&mut self, mut reading_values: Option<&mut Vec<ReadingValue>>, trimmed_value: &str, classification: &ValueClassification) {
        let mut add_reading_value = |profile: &mut ColumnProfile, reading_id: ValueReadingId, listed_value: ListedValue| {
            let reading_value = ReadingValue { listed_value, reading_id };
            if let Some(reading_values) = reading_values.as_deref_mut() {
                reading_values.push(reading_value);
            }
            profile.add_to_reading(reading_value, trimmed_value);
        };
        add_reading_value(self, ValueReadingId::Text, ListedValue::Text);

        // A value with one reading is counted once, for both separators. An ambiguous one counts once for each way of
        // reading it. The ranges are extended only for a value not counted before, because one seen again would leave
        // them as they are.
        if let Some(numeric_measure) = classification.numeric_measure {
            if classification.is_ambiguous {
                for decimal_separator_id in DECIMAL_SEPARATOR_IDS {
                    let Some(separator_measure) = measure_numeric_value(trimmed_value, decimal_separator_id) else {
                        continue;
                    };
                    let index = separator_index(decimal_separator_id);
                    extend_numeric_range(&mut self.numeric_ranges[index], separator_measure);
                    self.first_numbers[index].get_or_insert(separator_measure.numeric_value.as_f64());
                    let reading_id = if decimal_separator_id == DecimalSeparatorId::Comma { ValueReadingId::NumberComma } else { ValueReadingId::NumberPoint };
                    add_reading_value(self, reading_id, ListedValue::Number(separator_measure.numeric_value));
                }
            } else {
                let sort_value = numeric_measure.numeric_value.as_f64();
                extend_numeric_range(&mut self.shared_numeric_range, numeric_measure);
                self.first_numbers[0].get_or_insert(sort_value);
                self.first_numbers[1].get_or_insert(sort_value);
                add_reading_value(self, ValueReadingId::Number, ListedValue::Number(numeric_measure.numeric_value));
            }
        }

        if let Some(TemporalResult { milliseconds, subtype, .. }) = classification.temporal_result {
            if subtype == TemporalSubtype::Time {
                add_reading_value(self, ValueReadingId::Time, ListedValue::Milliseconds(milliseconds));
            } else if !classification.is_ambiguous {
                add_reading_value(self, ValueReadingId::Date, ListedValue::Milliseconds(milliseconds));
            } else {
                add_reading_value(self, ValueReadingId::DateMonthFirst, ListedValue::Milliseconds(milliseconds));
                if let Some(day_first_result) = read_day_first_temporal_value(trimmed_value) {
                    add_reading_value(self, ValueReadingId::DateDayFirst, ListedValue::Milliseconds(day_first_result.milliseconds));
                }
            }
        }
    }

    // Adds a value to one of its column's readings. A reading with samples kept apart shares its counts with another
    // reading, and each of the two samples every value.
    fn add_to_reading(&mut self, ReadingValue { listed_value, reading_id }: ReadingValue, trimmed_value: &str) {
        let reading = self.value_readings[reading_id as usize].get_or_insert_with(|| ValueReading { edges: ValueEdges::default(), histogram: ValueHistogram::new(reading_id.is_temporal()) });
        let sort_value = match listed_value {
            ListedValue::Text => {
                reading.edges.add_text(trimmed_value);
                return;
            }
            ListedValue::Milliseconds(milliseconds) => {
                reading.edges.add_number(milliseconds, || number_to_string(milliseconds));
                milliseconds
            }
            ListedValue::Number(numeric_value) => {
                reading.edges.add_number(numeric_value.as_f64(), || write_number(numeric_value));
                numeric_value.as_f64()
            }
        };
        let sample_indexes = reading_id.sample_indexes();
        if sample_indexes.is_empty() {
            reading.histogram.add_value(sort_value);
            return;
        }
        reading.histogram.add_counted_value(sort_value);
        for sample_index in sample_indexes {
            self.reading_samples[*sample_index].add_value(sort_value);
        }
    }

    // The figures of one reading. A reading of numbers or dates joins the values every reading reads alike with those
    // only it reads its way.
    fn resolve_value_reading(&self, reading_id: ValueReadingId) -> Option<ValueReading> {
        let Some(shared_reading_id) = reading_id.shared_reading_id() else {
            return self.value_readings[reading_id as usize].clone();
        };
        let shared_reading = self.value_readings[shared_reading_id as usize].as_ref();
        let own_reading = self.value_readings[reading_id as usize].as_ref();
        if shared_reading.is_none() && own_reading.is_none() {
            return None;
        }
        let first_value = match reading_id {
            ValueReadingId::NumberComma => self.first_numbers[0],
            ValueReadingId::NumberPoint => self.first_numbers[1],
            _ => None,
        };
        let value_sample = &self.reading_samples[reading_id.sample_indexes()[0]];
        Some(ValueReading {
            edges: merge_value_edges(shared_reading.map(|reading| &reading.edges), own_reading.map(|reading| &reading.edges)),
            histogram: merge_value_histograms(shared_reading.map(|reading| &reading.histogram), own_reading.map(|reading| &reading.histogram), value_sample, first_value),
        })
    }
}

fn extend_numeric_range(range: &mut NumericRange, measure: NumericMeasure) {
    extend_range(&mut range.decimals, measure.decimal_places);
    extend_range(&mut range.whole_digits, measure.whole_digit_count);
    if matches!(measure.numeric_value, NumericValue::Number(value) if value % 1.0 != 0.0) {
        range.has_fractional_value = true;
    }
}

// A number as an audit lists it.
fn write_number(numeric_value: NumericValue) -> String {
    match numeric_value {
        NumericValue::BigInt(value) => value.to_string(),
        NumericValue::Number(value) => number_to_string(value),
    }
}

fn select_value_reading_id(reading: ColumnReading) -> ValueReadingId {
    match reading.data_type_id {
        DataTypeId::Numeric if reading.decimal_separator_id == Some(DecimalSeparatorId::Comma) => ValueReadingId::NumberComma,
        DataTypeId::Numeric => ValueReadingId::NumberPoint,
        DataTypeId::Temporal if reading.data_subtype_id == Some("time") => ValueReadingId::Time,
        DataTypeId::Temporal if reading.date_order_id == Some(DateOrderId::DayFirst) => ValueReadingId::DateDayFirst,
        DataTypeId::Temporal => ValueReadingId::DateMonthFirst,
        _ => ValueReadingId::Text,
    }
}

// ── Completing

// Plain text fits every value. A text subtype, such as email, fits only the values written its way. Any other type fits
// the values read as that type.
fn is_fit_value(value: &str, type_key: &str, reading: ColumnReading) -> bool {
    if reading.data_type_id == DataTypeId::String {
        return reading.text_format_id.is_none_or(|text_format_id| is_text_format_value(value, text_format_id));
    }
    is_fit_type_key(type_key, reading.data_type_id)
}

// A value counted by its hash means nothing to the user, so it is left out of the lists.
fn is_shown_value(key: &str) -> bool {
    !key.starts_with(HASHED_VALUE_KEY_MARK)
}

impl ColumnProfile {
    // The sizes of the values that fit the column's type. A text subtype fits only the values written its way, and
    // plain text fits every value.
    fn select_valid_size_range(&self, reading: ColumnReading) -> ValueRange {
        if let (DataTypeId::String, Some(text_format_id)) = (reading.data_type_id, reading.text_format_id) {
            return self.text_format_size_ranges.iter().find(|(id, _)| *id == text_format_id).map_or_else(ValueRange::default, |(_, range)| *range);
        }
        let mut size_range = ValueRange::default();
        for (type_key, range) in &self.size_ranges {
            if is_fit_type_key(type_key, reading.data_type_id) {
                join_range(&mut size_range, *range);
            }
        }
        size_range
    }

    // Once a value has not been kept the counts are partial, so the list is empty. Until then, the values that do not
    // fit are listed apart from the valid ones, so a value that does not fit is never shown as one that does.
    fn complete_invalid_value_counts(&self, reading: ColumnReading) -> (Option<u64>, Vec<(String, u64)>) {
        if self.has_unkept_value {
            return (None, Vec::new());
        }
        let invalid_counts: Vec<(&str, u64)> =
            self.value_indexes.iter().map(|(key, index)| (&**key, &self.counted_values[*index])).filter(|(key, counted_value)| !is_fit_value(key, counted_value.type_key, reading)).map(|(key, counted_value)| (key, counted_value.count)).collect();
        let shown_counts = invalid_counts.iter().filter(|(key, _)| is_shown_value(key)).map(|(key, count)| (key.to_string(), *count)).collect();
        (Some(invalid_counts.len() as u64), select_listed_values(shown_counts).0)
    }

    // Once a value has not been kept the counts are partial, so only what can still be proved is kept: a repeat of a
    // valid value means not unique. A number or date is counted by the value it stands for, so '1' and '1.0' are one
    // value, and '1,5' is 1.5 or 15 depending on the decimal separator.
    fn construct_valid_value_counts(&self, reading: ColumnReading) -> ValueDistribution {
        let mut valid_counts: HashMap<String, u64> = HashMap::new();
        for (key, index) in &self.value_indexes {
            let counted_value = &self.counted_values[*index];
            if is_fit_value(key, counted_value.type_key, reading) {
                *valid_counts.entry(read_value_label(key, counted_value, reading).unwrap_or_else(|| key.to_string())).or_default() += counted_value.count;
            }
        }
        if self.has_unkept_value {
            // The values still kept have exact counts, but a value that came once the column kept no more is not among
            // them, so the most frequent of those kept may not be the most frequent of all.
            let has_repeated_value = self.repeated_type_keys.iter().any(|type_key| is_fit_type_key(type_key, reading.data_type_id));
            let repeated_counts = valid_counts.into_iter().filter(|(key, count)| *count > 1 && is_shown_value(key)).collect();
            return ValueDistribution {
                valid_counts_are_estimated: true,
                valid_distinct_value_count: self.estimate_valid_distinct_count(reading),
                valid_frequent_values: select_listed_values(repeated_counts).0,
                valid_is_unique: has_repeated_value.then_some(false),
                ..ValueDistribution::default()
            };
        }
        let valid_distinct_value_count = valid_counts.len() as u64;
        let valid_single_value_count = valid_counts.values().filter(|count| **count == 1).count() as u64;
        let (valid_frequent_values, valid_least_frequent_values) = select_listed_values(valid_counts.into_iter().filter(|(key, _)| is_shown_value(key)).collect());
        ValueDistribution {
            valid_distinct_value_count,
            valid_frequent_values,
            valid_is_unique: Some(valid_distinct_value_count > 0 && valid_single_value_count == valid_distinct_value_count),
            valid_least_frequent_values,
            valid_single_value_count: Some(valid_single_value_count),
            ..ValueDistribution::default()
        }
    }

    // The distinct values that fit the column's type. A column whose values were read as another type than it settled
    // on, such as whole numbers that are all compact dates, takes every value.
    fn estimate_valid_distinct_count(&self, reading: ColumnReading) -> u64 {
        let fit_sketches: Vec<&DistinctSketch> = self.distinct_sketches.iter().filter(|(type_key, _)| is_fit_type_key(type_key, reading.data_type_id)).map(|(_, sketch)| sketch).collect();
        if fit_sketches.is_empty() { estimate_distinct_count(&self.distinct_sketches.iter().map(|(_, sketch)| sketch).collect::<Vec<_>>()) } else { estimate_distinct_count(&fit_sketches) }
    }

    // The lowest and highest values, and for numbers, dates and times how many fall in each range, all from the reading
    // the column settled on. Text edges can hold values that do not fit a text subtype, so those are left out.
    fn add_value_range(&self, value_distribution: &mut ValueDistribution, reading: ColumnReading) {
        let reading_id = select_value_reading_id(reading);
        let Some(value_reading) = self.resolve_value_reading(reading_id) else {
            return;
        };
        let is_temporal = reading.data_type_id == DataTypeId::Temporal;
        let is_kept = |label: &str| reading_id != ValueReadingId::Text || is_fit_value(label, classify_value(Some(label)).map_or("", |classification| classification.type_key.as_str()), reading);
        let list_edge_values = |edge_values: &[super::value_distribution::EdgeValue]| -> Vec<(String, u64)> {
            edge_values
                .iter()
                .filter(|edge_value| is_kept(&edge_value.label))
                .map(|edge_value| {
                    let label = match &edge_value.sort_value {
                        SortValue::Number(milliseconds) if is_temporal => format_temporal_value(*milliseconds, reading.data_subtype_id).unwrap_or_else(|| edge_value.label.clone()),
                        _ => edge_value.label.clone(),
                    };
                    (label, edge_value.count)
                })
                .collect()
        };
        value_distribution.valid_highest_values = Some(list_edge_values(&value_reading.edges.highest));
        value_distribution.valid_lowest_values = Some(list_edge_values(&value_reading.edges.lowest));
        if reading_id == ValueReadingId::Text {
            return;
        }

        let format_bin_value = |value: f64| if is_temporal { format_temporal_value(round(value), reading.data_subtype_id).unwrap_or_else(|| number_to_string(value)) } else { number_to_string(value) };
        let histogram_bins = list_histogram_bins(&value_reading.histogram, self.determine_minimum_bin_width(reading));
        value_distribution.valid_value_bin_outliers = histogram_bins.outliers;
        value_distribution.valid_value_bins =
            Some(histogram_bins.bins.iter().map(|bin| ValueBin { count: bin.count, lower_value: format_bin_value(bin.lower_value), upper_value: format_bin_value(bin.upper_value) }).collect());
        value_distribution.valid_value_bins_are_log_scale = histogram_bins.is_log_scale;
    }

    // No range is narrower than the values can differ by: one in the last decimal place of a number, or a day for a
    // date.
    fn determine_minimum_bin_width(&self, reading: ColumnReading) -> f64 {
        if reading.data_type_id == DataTypeId::Temporal {
            return if reading.data_subtype_id == Some("date") { DAY_MILLISECONDS } else { 0.0 };
        }
        self.select_numeric_range(reading).decimals.max.map_or(0.0, |max_decimals| pow10(-(max_decimals as i64)))
    }

    // A sample of the values that do not fit, each with the type it was read as. Plain text fits every value, so a
    // plain text column has none. A text subtype, such as email, fits only the values written its way.
    fn complete_samples(&self, reading: ColumnReading) -> Vec<(String, &'static str)> {
        let is_text_column = reading.data_type_id == DataTypeId::String;
        let mut invalid_values = Vec::new();
        for (type_key, type_samples) in &self.samples {
            let is_invalid = |sample_value: &str| match reading.text_format_id.filter(|_| is_text_column) {
                Some(text_format_id) => !is_text_format_value(sample_value, text_format_id),
                None => !is_text_column && !is_fit_type_key(type_key, reading.data_type_id),
            };
            invalid_values.extend(type_samples.iter().filter(|sample_value| is_invalid(sample_value)).map(|sample_value| (sample_value.clone(), *type_key)));
        }
        invalid_values
    }
}

// The value a number or date stands for, written one way, as the column reads it. None for anything else. A value
// counted by its hash is read from its key, as the TypeScript reads it, which is never a number or a date.
fn read_value_label(key: &str, counted_value: &CountedValue, reading: ColumnReading) -> Option<String> {
    let key_classification;
    let classification = if is_shown_value(key) {
        &*counted_value.classification
    } else {
        key_classification = classify_value(Some(key))?;
        &key_classification
    };
    match reading.data_type_id {
        DataTypeId::Numeric => {
            let numeric_measure = classification.numeric_measure?;
            let measure = if classification.is_ambiguous { measure_numeric_value(key, reading.decimal_separator_id.unwrap_or(DecimalSeparatorId::Point))? } else { numeric_measure };
            Some(write_number(measure.numeric_value))
        }
        DataTypeId::Temporal => {
            let temporal_result = classification.temporal_result?;
            let is_day_first = classification.is_ambiguous && reading.date_order_id == Some(DateOrderId::DayFirst) && temporal_result.subtype != TemporalSubtype::Time;
            let temporal_result = if is_day_first { read_day_first_temporal_value(key)? } else { temporal_result };
            format_temporal_value(temporal_result.milliseconds, reading.data_subtype_id)
        }
        _ => None,
    }
}
