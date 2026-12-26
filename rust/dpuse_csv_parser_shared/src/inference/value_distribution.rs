//! How a column's values spread from lowest to highest, as `valueDistribution.ts` keeps it: the values at each end, and
//! counts on a grid of round steps from which the ranges an audit shows are made. Everything is counted as the values
//! arrive, so the whole column never has to be held. The arithmetic follows the TypeScript step for step, so both give
//! the same ranges and counts.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use super::javascript::{ceil_log2, compare_text, days_from_civil, floor_log10, pow10, round};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

/// The lowest and highest values seen, each with how often. A value only joins while it is beyond the furthest one
/// kept, and that limit only moves inward, so a value that drops out can never come back and every count kept is exact.
#[derive(Clone, Default)]
pub(super) struct ValueEdges {
    pub(super) highest: Vec<EdgeValue>, // Highest first.
    highest_limit: Option<SortValue>,   // The furthest value kept, once the list is full, so a value inside it is turned away with one comparison.
    pub(super) lowest: Vec<EdgeValue>,  // Lowest first.
    lowest_limit: Option<SortValue>,
}

/// What values are put in order by: a number or a time as it is, and text by its characters.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SortValue {
    Number(f64),
    Text(String),
}

#[derive(Clone, Debug)]
pub(super) struct EdgeValue {
    pub(super) count: u64,
    pub(super) label: String, // The value as it is listed, which is also what makes two values the same one.
    pub(super) sort_value: SortValue,
}

/// Counts of values on a grid of round steps. Numbers step by a power of ten, and dates and times by a calendar unit.
/// The grid starts fine and coarsens whenever the values span too many steps, and each coarser step holds whole finer
/// ones, so every count stays exact. The ranges shown are whole groups of steps, so their edges are round too. A sample
/// of the values, kept at random, shows where most of them lie when a few far from the rest would stretch the ranges
/// until nearly every value fell in one.
#[derive(Clone)]
pub(super) struct ValueHistogram {
    counts: Vec<u64>, // By step, counted from zero or from 1970. The steps counted never span as many places as the list has, so a step's place is its last few bits, and no two steps share one.
    first_step: f64,  // The lowest and highest steps counted, which the counts are read between.
    is_temporal: bool,
    last_step: f64,
    level: i64, // For numbers, the step's power of ten. For dates and times, an index into 'TEMPORAL_UNITS', then years, decades and so on.
    magnitude_counts: MagnitudeCounts, // Every number counted by its power of ten, for a log scale. Few enough to keep exactly.
    maximum: Option<f64>,
    minimum: Option<f64>,
    value_sample: ValueSample, // Its own, except where two readings of a column share its counts, when each reading keeps its sample apart.
    value_count: u64,
}

/// Values kept at random, seeded the same for every column, so an audit of the same values always keeps the same
/// sample.
#[derive(Clone)]
pub(super) struct ValueSample {
    random_state: u32,
    sample: Vec<f64>,
    value_count: u64,
}

/// The ranges, and when they leave out the values far from the rest, how many lie below and above them.
pub(super) struct HistogramBins {
    pub(super) bins: Vec<HistogramBin>,
    pub(super) outliers: Option<BinOutliers>,
    pub(super) is_log_scale: bool,
}

pub(super) struct HistogramBin {
    pub(super) count: u64,
    pub(super) lower_value: f64,
    pub(super) upper_value: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BinOutliers {
    pub above_count: u64,
    pub below_count: u64,
    pub is_estimated: bool,
}

// How many numbers lie in each power of ten, by its exponent: 1 to 9 under 0, 10 to 99 under 1.
#[derive(Clone, Default)]
struct MagnitudeCounts {
    negative: PowerCounts, // By the exponent of the number's size, so -10 to -99 is under 1.
    positive: PowerCounts,
    prior_exponent: i64, // The power of ten of the number counted last, where the search for the next one starts, because most of a column's numbers are of a similar size.
    zero_count: u64,
}

// Counts by power of ten, in a list with a place for every power a number can have, so counting a number takes one
// step however many powers its column holds. The list is set aside when the first number is counted, because most
// histograms of a file count dates or nothing.
#[derive(Clone, Default)]
struct PowerCounts {
    counts: Vec<u64>,
}

// A range of round width: a number of steps of one grid level.
#[derive(Clone, Copy)]
struct BinWidth {
    level: i64,
    step_count: f64,
}

struct PowerRanges {
    bins: Vec<HistogramBin>,
    larger_count: u64,
    smaller_count: u64,
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

pub(super) const DAY_MILLISECONDS: f64 = 86_400_000.0;
const EDGE_VALUE_COUNT: usize = 20; // Values kept at each end.
const MIN_POWER_EXPONENT: i64 = -324; // The power of ten of the smallest number there is, which is the first place in 'PowerCounts'.
const POWER_PLACE_COUNT: usize = 633; // A place for each power of ten up to 308, that of the largest number there is.
const STEP_PLACE_COUNT: usize = 1024; // Places for the counts of steps, more than 'MAX_STEP_SPAN' and a power of two, so a step's place is its last ten bits.
const STEP_PLACE_MASK: i64 = STEP_PLACE_COUNT as i64 - 1;
const MAX_STEP_SPAN: f64 = 1000.0; // The most steps the values may span before the grid coarsens, which bounds the counts kept.
const FIRST_LEVEL_DIGITS: f64 = 12.0; // How much finer than the first value the first numeric steps are.
const SNAP_TOLERANCE: f64 = 8.0 * f64::EPSILON; // A value this close to a step's edge is on it, so rounding error cannot move it into the step below.
const MAX_BIN_COUNT: f64 = 20.0; // The most ranges an audit reports.
const MAX_LEVEL_COUNT: i64 = 400; // More powers of ten than a number can span, so the search for a width always ends.
const NICE_MULTIPLES: [f64; 3] = [1.0, 2.0, 5.0]; // Round widths are these times a power of ten.
const SAMPLE_SIZE: usize = 4000; // Values kept at random: enough to place the middle of a column closely, and few enough to hold for every column.
const SAMPLE_SEED: u32 = 0x9E37_79B9;
const OUTLIER_SHARE: f64 = 0.01; // The share of values at each end that can be set apart from the ranges.
const OUTLIER_SPAN_RATIO: f64 = 10.0; // How many times wider than the middle 98% the whole spread must be before its far values are set apart.
const LOG_SCALE_CROWDED_SHARE: f64 = 0.8; // The share of the values in the fullest of the equal ranges above which they say too little.
const LOG_SCALE_MIN_POWER_COUNT: usize = 4; // The fewest powers of ten the values must span before a log scale says more than equal ranges.
const MAX_DATE_MILLISECONDS: f64 = 8.64e15; // The furthest from 1970 a JavaScript date reaches.
const DAYS_FROM_YEAR_ZERO_MARCH: f64 = 719_468.0; // Days from 1 March of year 0 to 1 January 1970.
const DAYS_PER_ERA: f64 = 146_097.0; // Days in 400 years, after which the calendar repeats.
const YEAR_LEVEL: i64 = 6; // The level of years, after the units in 'TEMPORAL_UNITS'. Each level above is ten times the one below.
const YEAR_MILLISECONDS: f64 = 365.2425 * DAY_MILLISECONDS; // On average, for choosing a width.

// Each unit's length in milliseconds and the round numbers of it a range can be. The last is months, by their average
// length.
const TEMPORAL_UNITS: [(f64, &[f64]); 6] = [
    (1.0, &[1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0]),
    (1000.0, &[1.0, 2.0, 5.0, 10.0, 15.0, 30.0]),
    (60_000.0, &[1.0, 2.0, 5.0, 10.0, 15.0, 30.0]),
    (3_600_000.0, &[1.0, 2.0, 3.0, 6.0, 12.0]),
    (DAY_MILLISECONDS, &[1.0, 2.0]),
    (YEAR_MILLISECONDS / 12.0, &[1.0, 2.0, 3.0, 6.0]),
];

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Edges

impl ValueEdges {
    /// A value's label is only made once the value is known to lie at an end, because writing a number as text costs
    /// more than everything else here, and most values lie between the ends.
    pub(super) fn add_number(&mut self, sort_value: f64, write_label: impl Fn() -> String) {
        if !matches!(self.lowest_limit, Some(SortValue::Number(limit)) if !(limit >= sort_value)) {
            self.lowest_limit = add_to_edge(&mut self.lowest, write_label(), SortValue::Number(sort_value), true);
        }
        if !matches!(self.highest_limit, Some(SortValue::Number(limit)) if !(limit <= sort_value)) {
            self.highest_limit = add_to_edge(&mut self.highest, write_label(), SortValue::Number(sort_value), false);
        }
    }

    pub(super) fn add_text(&mut self, value: &str) {
        if !matches!(&self.lowest_limit, Some(SortValue::Text(limit)) if compare_text(limit, value) == Ordering::Less) {
            self.lowest_limit = add_to_edge(&mut self.lowest, value.to_string(), SortValue::Text(value.to_string()), true);
        }
        if !matches!(&self.highest_limit, Some(SortValue::Text(limit)) if compare_text(limit, value) == Ordering::Greater) {
            self.highest_limit = add_to_edge(&mut self.highest, value.to_string(), SortValue::Text(value.to_string()), false);
        }
    }
}

/// Joins the lowest and highest values of two sets of values into those of both. Each list holds the furthest values of
/// its own set with exact counts, so the furthest of both are among them, and a value in both lists has its counts
/// added.
pub(super) fn merge_value_edges(left: Option<&ValueEdges>, right: Option<&ValueEdges>) -> ValueEdges {
    let highest = |edges: Option<&ValueEdges>| edges.map_or(Vec::new(), |edges| edges.highest.clone());
    let lowest = |edges: Option<&ValueEdges>| edges.map_or(Vec::new(), |edges| edges.lowest.clone());
    ValueEdges {
        highest: merge_edge_values(&highest(left), &highest(right), false),
        highest_limit: None,
        lowest: merge_edge_values(&lowest(left), &lowest(right), true),
        lowest_limit: None,
    }
}

// ── Histograms

impl ValueSample {
    pub(super) fn new() -> ValueSample {
        ValueSample { random_state: SAMPLE_SEED, sample: Vec::new(), value_count: 0 }
    }

    pub(super) fn add_value(&mut self, value: f64) {
        if value.is_finite() {
            self.value_count += 1;
            self.keep_value(value, self.value_count);
        }
    }

    // Keeps every value until the sample is full, then each new one in place of a random kept one, at a chance that
    // falls as the column grows, so every value is equally likely to be in the sample however long the column is.
    fn keep_value(&mut self, value: f64, value_count: u64) {
        if self.sample.len() < SAMPLE_SIZE {
            self.sample.push(value);
            return;
        }
        let index = (self.next_random() * value_count as f64).floor();
        if index < SAMPLE_SIZE as f64 {
            self.sample[index as usize] = value;
        }
    }

    // A small, fast generator (Mulberry32), seeded, so the sample is the same on every audit of the same values.
    fn next_random(&mut self) -> f64 {
        self.random_state = self.random_state.wrapping_add(0x6D2B_79F5);
        let mut state = self.random_state;
        state = (state ^ (state >> 15)).wrapping_mul(state | 1);
        state ^= state.wrapping_add((state ^ (state >> 7)).wrapping_mul(state | 61));
        f64::from(state ^ (state >> 14)) / 4_294_967_296.0
    }
}

impl ValueHistogram {
    pub(super) fn new(is_temporal: bool) -> ValueHistogram {
        ValueHistogram {
            counts: vec![0; STEP_PLACE_COUNT],
            first_step: f64::INFINITY,
            is_temporal,
            last_step: f64::NEG_INFINITY,
            level: 0,
            magnitude_counts: MagnitudeCounts::default(),
            maximum: None,
            minimum: None,
            value_sample: ValueSample::new(),
            value_count: 0,
        }
    }

    /// Counts a value and samples it.
    pub(super) fn add_value(&mut self, value: f64) {
        if value.is_finite() {
            self.add_counted_value(value);
            self.value_sample.keep_value(value, self.value_count);
        }
    }

    /// Counts a value without sampling it, for a histogram whose sample is kept apart.
    pub(super) fn add_counted_value(&mut self, value: f64) {
        if !value.is_finite() {
            return;
        }
        match (self.minimum, self.maximum) {
            (Some(minimum), Some(maximum)) => {
                if value < minimum || value > maximum {
                    let (minimum, maximum) = (minimum.min(value), maximum.max(value));
                    self.minimum = Some(minimum);
                    self.maximum = Some(maximum);
                    while self.key_step(maximum, self.level) - self.key_step(minimum, self.level) >= MAX_STEP_SPAN {
                        self.coarsen();
                    }
                }
            }
            _ => {
                self.level = if self.is_temporal { 0 } else { determine_first_numeric_level(value) };
                self.minimum = Some(value);
                self.maximum = Some(value);
            }
        }
        self.value_count += 1;
        self.add_step_count(self.key_step(value, self.level), 1);
        if !self.is_temporal {
            self.magnitude_counts.add_value(value);
        }
    }

    // Moves the grid up one level, merging the counts of the steps that now share one.
    fn coarsen(&mut self) {
        let (first_step, last_step, level) = (self.first_step, self.last_step, self.level);
        let counts = std::mem::replace(&mut self.counts, vec![0; STEP_PLACE_COUNT]);
        self.first_step = f64::INFINITY;
        self.last_step = f64::NEG_INFINITY;
        let mut step = first_step;
        while step <= last_step {
            let count = counts[find_step_place(step)];
            if count != 0 {
                let coarser_step = if self.is_temporal { self.key_step(self.start_step(step, level), level + 1) } else { (step / 10.0).floor() };
                self.add_step_count(coarser_step, count);
            }
            step += 1.0;
        }
        self.level += 1;
    }

    fn add_step_count(&mut self, step: f64, count: u64) {
        if count == 0 {
            return;
        }
        self.counts[find_step_place(step)] += count;
        if step < self.first_step {
            self.first_step = step;
        }
        if step > self.last_step {
            self.last_step = step;
        }
    }

    // The step that holds a value, at a level of the grid.
    fn key_step(&self, value: f64, level: i64) -> f64 {
        if !self.is_temporal {
            return snap_floor(if level < 0 { value * pow10(-level) } else { value / pow10(level) });
        }
        if level < YEAR_LEVEL - 1 {
            return (value / TEMPORAL_UNITS[level.max(0) as usize].0).floor(); // Fixed lengths, from milliseconds to days.
        }
        let month_count = count_months(value);
        if level == YEAR_LEVEL - 1 { month_count } else { ((month_count / 12.0).floor() / pow10(level - YEAR_LEVEL)).floor() }
    }

    // Where a step starts.
    fn start_step(&self, step: f64, level: i64) -> f64 {
        if !self.is_temporal {
            return if level < 0 { step / pow10(-level) } else { step * pow10(level) };
        }
        if level < YEAR_LEVEL - 1 {
            return step * TEMPORAL_UNITS[level.max(0) as usize].0;
        }
        if level == YEAR_LEVEL - 1 {
            let year = (step / 12.0).floor();
            start_month(year, step - year * 12.0)
        } else {
            start_month(step * pow10(level - YEAR_LEVEL), 0.0)
        }
    }

    // The range, counted from zero or from 1970, that holds a step of the grid.
    fn assign_bin(&self, step: f64, width: BinWidth) -> f64 {
        if self.is_temporal { (self.key_step(self.start_step(step, self.level), width.level) / width.step_count).floor() } else { (step / (width.step_count * pow10(width.level - self.level))).floor() }
    }

    fn start_bin(&self, bin: f64, width: BinWidth) -> f64 {
        if self.is_temporal { self.start_step(bin * width.step_count, width.level) } else { self.start_step(bin * width.step_count * pow10(width.level - self.level), self.level) }
    }

    // The range of a round width that holds a value, counted from zero or from 1970.
    fn assign_value_bin(&self, value: f64, width: BinWidth) -> f64 {
        if self.is_temporal {
            return (self.key_step(value, width.level) / width.step_count).floor();
        }
        snap_floor(if width.level < 0 { (value * pow10(-width.level)) / width.step_count } else { value / (width.step_count * pow10(width.level)) })
    }

    fn start_value_bin(&self, bin: f64, width: BinWidth) -> f64 {
        if self.is_temporal {
            return self.start_step(bin * width.step_count, width.level);
        }
        if width.level < 0 { (bin * width.step_count) / pow10(-width.level) } else { bin * width.step_count * pow10(width.level) }
    }
}

/// Joins the counts of two sets of values into the histogram one reading of a column would have built from them all:
/// the values its readings read alike, counted once, and the values only this reading reads its way. The grid's level
/// depends only on the first value counted and on the lowest and highest, so it is found again from those, and each
/// set's counts are coarsened to it and added. 'first_value' is the first number the reading counted, and is not needed
/// for dates and times, whose grid always starts at its finest. The sample is the reading's own.
pub(super) fn merge_value_histograms(left: Option<&ValueHistogram>, right: Option<&ValueHistogram>, value_sample: &ValueSample, first_value: Option<f64>) -> ValueHistogram {
    let parts: Vec<&ValueHistogram> = [left, right].into_iter().flatten().collect();
    let mut histogram = ValueHistogram::new(parts.iter().any(|part| part.is_temporal));
    histogram.value_sample = value_sample.clone();
    let minimum = parts.iter().filter_map(|part| part.minimum).reduce(f64::min);
    let maximum = parts.iter().filter_map(|part| part.maximum).reduce(f64::max);
    let (Some(minimum), Some(maximum)) = (minimum, maximum) else {
        return histogram;
    };
    histogram.minimum = Some(minimum);
    histogram.maximum = Some(maximum);

    histogram.level = match first_value {
        Some(first_value) if !histogram.is_temporal => determine_first_numeric_level(first_value),
        _ => 0,
    };
    while histogram.key_step(maximum, histogram.level) - histogram.key_step(minimum, histogram.level) >= MAX_STEP_SPAN {
        histogram.level += 1;
    }
    histogram.level = parts.iter().map(|part| part.level).fold(histogram.level, i64::max); // A set's counts cannot be made finer.
    for part in parts {
        let mut coarse_part = part.clone();
        while coarse_part.level < histogram.level {
            coarse_part.coarsen();
        }
        let mut step = coarse_part.first_step;
        while step <= coarse_part.last_step {
            histogram.add_step_count(step, coarse_part.counts[find_step_place(step)]);
            step += 1.0;
        }
        for (exponent, count) in part.magnitude_counts.negative.list() {
            histogram.magnitude_counts.negative.add(exponent, count);
        }
        for (exponent, count) in part.magnitude_counts.positive.list() {
            histogram.magnitude_counts.positive.add(exponent, count);
        }
        histogram.magnitude_counts.zero_count += part.magnitude_counts.zero_count;
        histogram.value_count += part.value_count;
    }
    histogram
}

/// About as many ranges as Sturges' rule gives for the number of values, each of a round width no narrower than
/// 'minimum_width', such as one for whole numbers or a day for dates. Ranges between the values that hold none are
/// kept, because a gap is part of the shape. When every value is the same, there is one range that starts and ends at
/// it. When a few values lie far beyond the rest, the ranges cover only the middle of them, and the others are counted
/// apart. Numbers that span many powers of ten, and crowd into one of the equal ranges anyway, get a log scale instead.
pub(super) fn list_histogram_bins(histogram: &ValueHistogram, minimum_width: f64) -> HistogramBins {
    let (Some(minimum), Some(maximum)) = (histogram.minimum, histogram.maximum) else {
        return HistogramBins { bins: Vec::new(), outliers: None, is_log_scale: false };
    };
    if minimum == maximum {
        return HistogramBins { bins: vec![HistogramBin { count: histogram.value_count, lower_value: minimum, upper_value: maximum }], outliers: None, is_log_scale: false };
    }
    let target_count = MAX_BIN_COUNT.min(ceil_log2(histogram.value_count) + 1.0);
    let middle_bins = find_middle_range(histogram, minimum, maximum).and_then(|middle_range| list_middle_bins(histogram, middle_range, target_count, minimum_width));
    let linear_bins = middle_bins.unwrap_or_else(|| HistogramBins { bins: list_grid_bins(histogram, minimum, maximum, target_count, minimum_width), outliers: None, is_log_scale: false });
    if !histogram.is_temporal && is_log_scale_clearer(&histogram.magnitude_counts, &linear_bins.bins) { list_log_bins(&histogram.magnitude_counts) } else { linear_bins }
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Edges

// Whether one value lies further toward an end than another. Text is never compared with a number, because a reading
// holds one or the other.
fn is_beyond(is_lowest: bool, left: &SortValue, right: &SortValue) -> bool {
    match (left, right) {
        (SortValue::Number(left), SortValue::Number(right)) => if is_lowest { left < right } else { left > right },
        (SortValue::Text(left), SortValue::Text(right)) => compare_text(left, right) == if is_lowest { Ordering::Less } else { Ordering::Greater },
        _ => false,
    }
}

// A value inside the limit of a full list never comes here, because it is neither listed nor ever to be. Gives the
// list's limit once the value is in.
fn add_to_edge(values: &mut Vec<EdgeValue>, label: String, sort_value: SortValue, is_lowest: bool) -> Option<SortValue> {
    if let Some(kept_value) = values.iter_mut().find(|edge_value| edge_value.label == label) {
        kept_value.count += 1;
    } else {
        let index = values.iter().position(|edge_value| is_beyond(is_lowest, &sort_value, &edge_value.sort_value)).unwrap_or(values.len());
        values.insert(index, EdgeValue { count: 1, label, sort_value });
        values.truncate(EDGE_VALUE_COUNT);
    }
    if values.len() >= EDGE_VALUE_COUNT { values.last().map(|edge_value| edge_value.sort_value.clone()) } else { None }
}

// A value takes its place among those already listed as one arriving later would: after any it ties with.
fn merge_edge_values(left: &[EdgeValue], right: &[EdgeValue], is_lowest: bool) -> Vec<EdgeValue> {
    let mut values = left.to_vec();
    for right_value in right {
        match values.iter_mut().find(|edge_value| edge_value.label == right_value.label) {
            Some(kept_value) => kept_value.count += right_value.count,
            None => {
                let index = values.iter().position(|edge_value| is_beyond(is_lowest, &right_value.sort_value, &edge_value.sort_value)).unwrap_or(values.len());
                values.insert(index, right_value.clone());
            }
        }
    }
    values.truncate(EDGE_VALUE_COUNT);
    values
}

// ── Grid

// A step's place in the counts, which is its last ten bits. JavaScript takes a step that is not a number as zero.
fn find_step_place(step: f64) -> usize {
    if step.is_finite() { (step as i64 & STEP_PLACE_MASK) as usize } else { 0 }
}

fn determine_first_numeric_level(value: f64) -> i64 {
    if value == 0.0 { -FIRST_LEVEL_DIGITS as i64 } else { (floor_log10(value.abs()) - FIRST_LEVEL_DIGITS) as i64 }
}

// Rounds down, except that a value a rounding error short of a whole number is taken as that number.
fn snap_floor(scaled_value: f64) -> f64 {
    let nearest = round(scaled_value);
    if (scaled_value - nearest).abs() <= SNAP_TOLERANCE * scaled_value.abs().max(1.0) { nearest } else { scaled_value.floor() }
}

// The months from the start of year 0 to a time's month, in UTC, worked out from its day number (Howard Hinnant's civil
// calendar algorithm). The calendar is counted from 1 March, so a leap day falls at the end of its year.
fn count_months(milliseconds: f64) -> f64 {
    let day_number = (milliseconds / DAY_MILLISECONDS).floor() + DAYS_FROM_YEAR_ZERO_MARCH;
    let era = (day_number / DAYS_PER_ERA).floor();
    let day_of_era = day_number - era * DAYS_PER_ERA;
    let year_of_era = ((day_of_era - (day_of_era / 1460.0).floor() + (day_of_era / 36_524.0).floor() - (day_of_era / 146_096.0).floor()) / 365.0).floor();
    let day_of_year = day_of_era - (365.0 * year_of_era + (year_of_era / 4.0).floor() - (year_of_era / 100.0).floor());
    let month_from_march = ((5.0 * day_of_year + 2.0) / 153.0).floor();
    let month = if month_from_march < 10.0 { month_from_march + 2.0 } else { month_from_march - 10.0 }; // January is 0.
    let year = year_of_era + era * 400.0 + if month <= 1.0 { 1.0 } else { 0.0 };
    year * 12.0 + month
}

// The time a month starts, or not a number when it is beyond what JavaScript's dates hold. A month is from 0.
fn start_month(year: f64, month: f64) -> f64 {
    if !year.is_finite() || !month.is_finite() || year.abs() > 1e6 {
        return f64::NAN;
    }
    let month_count = year.trunc() as i64 * 12 + month.trunc() as i64;
    let milliseconds = days_from_civil(month_count.div_euclid(12), month_count.rem_euclid(12) as u32 + 1, 1) as f64 * DAY_MILLISECONDS;
    if milliseconds.abs() > MAX_DATE_MILLISECONDS { f64::NAN } else { milliseconds }
}

// ── Ranges

// The round widths a range can take, narrowest first, from the first at least 'goal_width' wide. Each is whole steps
// of the grid, so a range never splits a step.
fn list_numeric_bin_widths(grid_level: f64, goal_width: f64) -> impl Iterator<Item = BinWidth> {
    let first_level = grid_level.max(floor_log10(goal_width) - 1.0);
    let levels = if grid_level.is_finite() && first_level.is_finite() { first_level as i64..grid_level as i64 + MAX_LEVEL_COUNT } else { 0..0 };
    levels.flat_map(move |level| NICE_MULTIPLES.into_iter().filter(move |multiple| multiple * pow10(level) >= goal_width).map(move |step_count| BinWidth { level, step_count }))
}

// Calendar units first, then years in round numbers that are whole steps of a grid already counting decades or more.
fn list_temporal_bin_widths(grid_level: i64, goal_width: f64) -> impl Iterator<Item = BinWidth> {
    let unit_widths = TEMPORAL_UNITS.into_iter().enumerate().flat_map(move |(level, (milliseconds, multiples))| {
        multiples.iter().filter(move |multiple| level as i64 >= grid_level && milliseconds * **multiple >= goal_width).map(move |multiple| BinWidth { level: level as i64, step_count: *multiple })
    });
    let grid_years = pow10((grid_level - YEAR_LEVEL).max(0));
    let year_widths = list_numeric_bin_widths(0.0, goal_width / YEAR_MILLISECONDS).filter_map(move |width| {
        let years = width.step_count * pow10(width.level);
        (years % grid_years == 0.0).then_some(BinWidth { level: YEAR_LEVEL, step_count: years })
    });
    unit_widths.chain(year_widths)
}

// Every value, counted exactly from the grid.
fn list_grid_bins(histogram: &ValueHistogram, minimum: f64, maximum: f64, target_count: f64, minimum_width: f64) -> Vec<HistogramBin> {
    let goal_width = ((maximum - minimum) / target_count).max(minimum_width);
    let bin_widths: Box<dyn Iterator<Item = BinWidth>> =
        if histogram.is_temporal { Box::new(list_temporal_bin_widths(histogram.level, goal_width)) } else { Box::new(list_numeric_bin_widths(histogram.level as f64, goal_width)) };
    for width in bin_widths {
        let first_bin = histogram.assign_bin(histogram.first_step, width);
        let last_bin = histogram.assign_bin(histogram.last_step, width);
        let bin_count = last_bin - first_bin + 1.0;
        if bin_count > MAX_BIN_COUNT {
            continue;
        }
        let mut bin_counts = vec![0_u64; if bin_count >= 0.0 { bin_count as usize } else { 0 }]; // Not a number, when a bin is beyond what a date holds, makes no ranges.
        let mut step = histogram.first_step;
        while step <= histogram.last_step {
            let index = histogram.assign_bin(step, width) - first_bin;
            if index >= 0.0 && (index as usize) < bin_counts.len() {
                bin_counts[index as usize] += histogram.counts[find_step_place(step)];
            }
            step += 1.0;
        }
        return bin_counts
            .into_iter()
            .enumerate()
            .map(|(index, count)| HistogramBin { count, lower_value: histogram.start_bin(first_bin + index as f64, width), upper_value: histogram.start_bin(first_bin + index as f64 + 1.0, width) })
            .collect();
    }
    Vec::new()
}

// The middle 98% of the values, judged from the sample, when the whole spread is many times wider. None when the values
// are spread evenly enough for every one to share the ranges, as a short column's always are.
fn find_middle_range(histogram: &ValueHistogram, minimum: f64, maximum: f64) -> Option<(f64, f64)> {
    let mut sorted_sample = histogram.value_sample.sample.clone();
    sorted_sample.sort_by(f64::total_cmp);
    let last_index = sorted_sample.len().checked_sub(1)? as f64;
    let lower = sorted_sample[(last_index * OUTLIER_SHARE).floor() as usize];
    let upper = *sorted_sample.get((last_index * (1.0 - OUTLIER_SHARE)).ceil() as usize)?;
    (upper > lower && maximum - minimum > OUTLIER_SPAN_RATIO * (upper - lower)).then_some((lower, upper))
}

// Ranges of round width over the middle values, counted from the sample, with the values beyond them counted apart. The
// sample holds every value of a short column, so its counts are exact. A long column's are scaled up from the sample.
fn list_middle_bins(histogram: &ValueHistogram, (lower, upper): (f64, f64), target_count: f64, minimum_width: f64) -> Option<HistogramBins> {
    let sample = &histogram.value_sample.sample;
    let value_count = histogram.value_count;
    let goal_width = ((upper - lower) / target_count).max(minimum_width);
    let bin_widths: Box<dyn Iterator<Item = BinWidth>> =
        if histogram.is_temporal { Box::new(list_temporal_bin_widths(0, goal_width)) } else { Box::new(list_numeric_bin_widths(floor_log10(goal_width) - 1.0, goal_width)) };
    let is_estimated = value_count > sample.len() as u64;
    let scale_count = |count: u64| if is_estimated { round((count as f64 * value_count as f64) / sample.len() as f64) as u64 } else { count };
    for width in bin_widths {
        let first_bin = histogram.assign_value_bin(lower, width);
        let last_bin = histogram.assign_value_bin(upper, width);
        let bin_count = last_bin - first_bin + 1.0;
        if bin_count > MAX_BIN_COUNT {
            continue;
        }
        // How many of the sample's values fall in each range, and below and above them all.
        let mut bin_counts = vec![0_u64; if bin_count >= 0.0 { bin_count as usize } else { 0 }];
        let (mut below_count, mut above_count) = (0, 0);
        for value in sample {
            let bin = histogram.assign_value_bin(*value, width);
            if bin < first_bin {
                below_count += 1;
            } else if bin > last_bin {
                above_count += 1;
            } else if let Some(bin_count) = bin_counts.get_mut((bin - first_bin) as usize) {
                *bin_count += 1;
            }
        }
        let lower_edge = histogram.start_value_bin(first_bin, width);
        let upper_edge = histogram.start_value_bin(last_bin + 1.0, width);
        return Some(HistogramBins {
            bins: bin_counts
                .into_iter()
                .enumerate()
                .map(|(index, count)| HistogramBin {
                    count: scale_count(count),
                    lower_value: histogram.start_value_bin(first_bin + index as f64, width),
                    upper_value: histogram.start_value_bin(first_bin + index as f64 + 1.0, width),
                })
                .collect(),
            is_log_scale: false,
            outliers: Some(BinOutliers {
                above_count: scale_count(above_count).max(u64::from(histogram.maximum.is_some_and(|maximum| maximum >= upper_edge))), // A sample can miss the furthest values, but the maximum shows there is at least one.
                below_count: scale_count(below_count).max(u64::from(histogram.minimum.is_some_and(|minimum| minimum < lower_edge))),
                is_estimated,
            }),
        });
    }
    None
}

// ── Log Scale

impl MagnitudeCounts {
    fn add_value(&mut self, value: f64) {
        if value == 0.0 {
            self.zero_count += 1;
            return;
        }
        // The power of ten a size lies in: the one it is at least, while less than the next. Found by stepping from the
        // last one through the powers themselves, which is exact where a logarithm can land just off a whole number.
        let size = value.abs();
        let mut exponent = self.prior_exponent;
        while size < pow10(exponent) {
            exponent -= 1;
        }
        while size >= pow10(exponent + 1) {
            exponent += 1;
        }
        self.prior_exponent = exponent;
        if value < 0.0 { &mut self.negative } else { &mut self.positive }.add(exponent, 1);
    }
}

impl PowerCounts {
    fn add(&mut self, exponent: i64, count: u64) {
        if self.counts.is_empty() {
            self.counts = vec![0; POWER_PLACE_COUNT];
        }
        self.counts[(exponent - MIN_POWER_EXPONENT).clamp(0, POWER_PLACE_COUNT as i64 - 1) as usize] += count;
    }

    // The powers that hold a number, lowest first, each with its count.
    fn list(&self) -> impl Iterator<Item = (i64, u64)> + '_ {
        self.counts.iter().enumerate().filter(|(_, count)| **count != 0).map(|(place, count)| (place as i64 + MIN_POWER_EXPONENT, *count))
    }

    fn to_map(&self) -> BTreeMap<i64, u64> {
        self.list().collect()
    }
}

// Equal ranges say little when most values fall in one of them, as when a column mixes small rates with national
// totals. A log scale then shows how many values are in the units, the thousands, the billions and so on.
fn is_log_scale_clearer(magnitude_counts: &MagnitudeCounts, bins: &[HistogramBin]) -> bool {
    if magnitude_counts.negative.list().count() + magnitude_counts.positive.list().count() < LOG_SCALE_MIN_POWER_COUNT {
        return false;
    }
    let total_count: u64 = bins.iter().map(|bin| bin.count).sum();
    let fullest_count = bins.iter().map(|bin| bin.count).max().unwrap_or(0);
    total_count > 0 && fullest_count as f64 / total_count as f64 > LOG_SCALE_CROWDED_SHARE
}

// One range for each power of ten, or a few together when there are too many to show. The ranges cover the middle 98%
// of the values by size, so a few far larger or far smaller than the rest do not stretch the scale. Larger ones are
// counted apart, positive above the ranges and negative below. Smaller ones join zero in one range around it, such as
// -0.01 to 0.01. Every count is exact. Groups start at a power that is a multiple of their size, such as 1 to 10,000
// then 10,000 to 100 million, so negative and positive numbers share the same edges. Negative numbers come first,
// largest in size first, then the range around zero, then positive numbers. Powers of ten between the values that hold
// none are kept, because a gap is part of the shape.
fn list_log_bins(magnitude_counts: &MagnitudeCounts) -> HistogramBins {
    let (negative, positive, zero_count) = (&magnitude_counts.negative.to_map(), &magnitude_counts.positive.to_map(), &magnitude_counts.zero_count);
    let (lowest_exponent, highest_exponent) = find_middle_exponents(negative, positive);
    let has_smaller_values = *zero_count > 0 || negative.keys().chain(positive.keys()).any(|exponent| *exponent < lowest_exponent);
    let maximum_group_count = MAX_BIN_COUNT as i64 - i64::from(has_smaller_values);
    let highest_negative_exponent = negative.keys().copied().filter(|exponent| *exponent <= highest_exponent).max();
    let highest_positive_exponent = positive.keys().copied().filter(|exponent| *exponent <= highest_exponent).max();
    let count_groups = |highest: Option<i64>, powers_per_bin: i64| highest.map_or(0, |highest| highest.div_euclid(powers_per_bin) - lowest_exponent.div_euclid(powers_per_bin) + 1);
    let mut powers_per_bin = 1;
    while count_groups(highest_negative_exponent, powers_per_bin) + count_groups(highest_positive_exponent, powers_per_bin) > maximum_group_count {
        powers_per_bin += 1;
    }
    let first_group = lowest_exponent.div_euclid(powers_per_bin);
    let negative_ranges = count_power_ranges(negative, first_group, highest_negative_exponent, powers_per_bin);
    let positive_ranges = count_power_ranges(positive, first_group, highest_positive_exponent, powers_per_bin);
    let smallest_edge = pow10(first_group * powers_per_bin);
    let smaller_count = zero_count + negative_ranges.smaller_count + positive_ranges.smaller_count;

    let mut bins: Vec<HistogramBin> = negative_ranges.bins.into_iter().rev().map(|bin| HistogramBin { count: bin.count, lower_value: -bin.upper_value, upper_value: -bin.lower_value }).collect();
    if smaller_count > 0 {
        bins.push(HistogramBin {
            count: smaller_count,
            lower_value: if negative_ranges.smaller_count > 0 { -smallest_edge } else { 0.0 },
            upper_value: if positive_ranges.smaller_count > 0 { smallest_edge } else { 0.0 },
        });
    }
    bins.extend(positive_ranges.bins);
    let has_outliers = negative_ranges.larger_count + positive_ranges.larger_count > 0;
    let outliers = has_outliers.then_some(BinOutliers { above_count: positive_ranges.larger_count, below_count: negative_ranges.larger_count, is_estimated: false });
    HistogramBins { bins, outliers, is_log_scale: true }
}

// The powers of ten that hold the middle 98% of the values by size, counted exactly, lowest then highest. An end is
// left where it is when the sizes beyond it reach no more than one power further, because then they stretch the scale
// too little to set apart.
fn find_middle_exponents(negative: &BTreeMap<i64, u64>, positive: &BTreeMap<i64, u64>) -> (i64, i64) {
    let mut counts = negative.clone();
    for (exponent, count) in positive {
        *counts.entry(*exponent).or_default() += count;
    }
    let total_count = counts.values().sum::<u64>() as f64;
    let mut running_count = 0.0;
    let (mut lowest_exponent, mut highest_exponent) = (None, None);
    for (exponent, count) in &counts {
        running_count += *count as f64;
        if lowest_exponent.is_none() && running_count > total_count * OUTLIER_SHARE {
            lowest_exponent = Some(*exponent);
        }
        if highest_exponent.is_none() && running_count >= total_count * (1.0 - OUTLIER_SHARE) {
            highest_exponent = Some(*exponent);
        }
    }
    let first_exponent = counts.keys().next().copied().unwrap_or(0);
    let last_exponent = counts.keys().next_back().copied().unwrap_or(0);
    let (lowest_exponent, highest_exponent) = (lowest_exponent.unwrap_or(first_exponent), highest_exponent.unwrap_or(last_exponent));
    (if lowest_exponent - first_exponent <= 1 { first_exponent } else { lowest_exponent }, if last_exponent - highest_exponent <= 1 { last_exponent } else { highest_exponent })
}

// One sign's ranges of sizes, smallest first, each 'powers_per_bin' powers of ten wide, from the shared first group to
// the group of its highest power in the middle. Sizes below the first group and above the last are counted apart.
fn count_power_ranges(counts: &BTreeMap<i64, u64>, first_group: i64, highest_exponent: Option<i64>, powers_per_bin: i64) -> PowerRanges {
    let group_count = highest_exponent.map_or(0, |highest_exponent| highest_exponent.div_euclid(powers_per_bin) - first_group + 1).max(0);
    let mut bin_counts = vec![0_u64; group_count as usize];
    let (mut larger_count, mut smaller_count) = (0, 0);
    for (exponent, count) in counts {
        let index = exponent.div_euclid(powers_per_bin) - first_group;
        if index < 0 {
            smaller_count += count;
        } else if index >= group_count {
            larger_count += count;
        } else {
            bin_counts[index as usize] += count;
        }
    }
    let bins = bin_counts
        .into_iter()
        .enumerate()
        .map(|(index, count)| HistogramBin { count, lower_value: pow10((first_group + index as i64) * powers_per_bin), upper_value: pow10((first_group + index as i64 + 1) * powers_per_bin) })
        .collect();
    PowerRanges { bins, larger_count, smaller_count }
}
