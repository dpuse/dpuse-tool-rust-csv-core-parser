//! Date and time inference, as `temporalInference.ts` does it. A value is split once into its parts and the delimiters
//! between them, and compared with each format in turn. The first format that fits is the value's format.

use std::sync::OnceLock;

use super::{CharacterClass, DateOrderId, TypeKey, classify_character, is_ascii_digits, is_whitespace, js_number, trim, trim_end, utf16_length};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TemporalSubtype {
    Date,
    DateTime,
    Time,
}

impl TemporalSubtype {
    pub fn type_key(self) -> TypeKey {
        match self {
            TemporalSubtype::Date => TypeKey::TemporalDate,
            TemporalSubtype::DateTime => TypeKey::TemporalDateTime,
            TemporalSubtype::Time => TypeKey::TemporalTime,
        }
    }
}

/// A value read as a date, a time or both. A value with no time zone is taken as UTC, so the same text is the same
/// value wherever it is read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemporalResult {
    pub format: &'static str, // The pattern the value matched, such as 'yyyy-MM-dd'.
    pub milliseconds: f64,    // Since 1970, in UTC. A time is on 1 January 1970. Not a number when it is beyond what JavaScript's dates hold.
    pub subtype: TemporalSubtype,
}

/// What a value read with a format shows about its column's day and month order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DateOrderEvidence {
    Ambiguous,
    Proven(DateOrderId),
}

// A format split into its parts and the delimiters between them, each flagged as a delimiter or not.
struct FormatConfig {
    delimiter_flags: Vec<bool>,
    format: String,
    segments: Vec<String>,
}

// A time format's parts, with a 'Z' added when the format ends in one.
struct TimeFormatConfig {
    format: &'static str,
    format_parts: Vec<&'static str>,
    is_trailing_zulu_expected: bool,
}

#[derive(Default)]
struct DateTimeValues {
    day: Option<f64>,
    hour: f64,
    millisecond: f64,
    minute: f64,
    month: Option<f64>, // From 0, as JavaScript counts months.
    second: f64,
    time_zone_offset: f64, // In minutes.
    year: Option<f64>,
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

const DATE_TIME_FORMATS: [&str; 32] = [
    "yyyy-MM-ddTHH:mm:ss.SSSZ",
    "yyyy-MM-ddTHH:mm:ssZ",
    "yyyy/MM/dd HH:mm:ss.SSS z",
    "yyyy-MM-dd HH:mm:ss.SSS z",
    "MM/dd/yyyy HH:mm:ss.SSS z",
    "dd/MM/yyyy HH:mm:ss.SSS z",
    "yyyy/MM/dd HH:mm:ss z",
    "yyyy-MM-dd HH:mm:ss z",
    "MM/dd/yyyy HH:mm:ss z",
    "dd/MM/yyyy HH:mm:ss z",
    "yyyy/MM/dd HH:mm:ss.SSS",
    "yyyy-MM-dd HH:mm:ss.SSS",
    "MM/dd/yyyy HH:mm:ss.SSS",
    "dd/MM/yyyy HH:mm:ss.SSS",
    "dd MMM yyyy HH:mm:ss.SSS z",
    "MMM dd yyyy HH:mm:ss.SSS z",
    "dd MMM yyyy HH:mm:ss.SSS",
    "MMM dd yyyy HH:mm:ss.SSS",
    "yyyy/MM/dd HH:mm:ss",
    "yyyy-MM-dd HH:mm:ss",
    "MM/dd/yyyy HH:mm:ss",
    "dd/MM/yyyy HH:mm:ss",
    "dd MMM yyyy HH:mm:ss",
    "MMM dd yyyy HH:mm:ss",
    "dd-MMM-yyyy HH:mm:ss",
    "MMM-dd-yyyy HH:mm:ss",
    "yyyy/MM/dd HH:mm",
    "yyyy-MM-dd HH:mm",
    "MM/dd/yyyy HH:mm",
    "dd/MM/yyyy HH:mm",
    "dd MMM yyyy HH:mm",
    "MMM dd yyyy HH:mm",
];
const DATE_FORMATS: [&str; 10] = ["yyyy/MM/dd", "yyyy-MM-dd", "MM/dd/yyyy", "dd/MM/yyyy", "MM-dd-yyyy", "dd-MM-yyyy", "dd MMM yyyy", "MMM dd yyyy", "dd-MMM-yyyy", "MMM-dd-yyyy"];
const TIME_FORMATS: [&str; 10] =
    ["HH:mm:ss.SSSZ", "HH:mm:ssZ", "HH:mm:ss.SSS z", "HH:mm:ss z", "hh:mm:ss.SSS a", "HH:mm:ss.SSS", "hh:mm:ss a", "HH:mm:ss", "hh:mm a", "HH:mm"];

// Compact constants. Written with no separators, any whole number of the right length could pass, so the year must
// fall in this range.
const COMPACT_DATE_FORMAT: &str = "yyyyMMdd";
const COMPACT_MAX_YEAR: i64 = 2099;
const COMPACT_MIN_YEAR: i64 = 1900;

const MONTH_NAMES: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const NUMERIC_TIME_ZONE_LENGTHS: [usize; 3] = [6, 5, 3]; // '+05:30', '+0530' and '+05'.
const SHORT_MONTH_NAME_LENGTH: usize = 3;

const DAY_MILLISECONDS: f64 = 86_400_000.0;
const MAX_DATE_MILLISECONDS: f64 = 8.64e15; // The furthest from 1970 a JavaScript date reaches.
const MAX_DATE_YEAR: f64 = 275_760.0; // The last year a JavaScript date reaches.
const MIN_DATE_YEAR: f64 = 100.0; // JavaScript takes a year below 100 as one of the 1900s, so such a year never reads back as itself.

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

/// Attempts to read a value as a date and time, a date, or a time, in that order.
pub fn infer_temporal_value(trimmed_value: &str, date_order_id: Option<DateOrderId>) -> Option<TemporalResult> {
    // Every format has a numeric part, so a value with no digit, such as most text, is not tried against them. Nor is a
    // value no date or time can start with, such as a web address or an email address.
    let first_byte = *trimmed_value.as_bytes().first()?;
    let can_start = first_byte.is_ascii_digit() || matches!(first_byte.to_ascii_lowercase(), b'+' | b':' | b'a' | b'd' | b'f' | b'j' | b'm' | b'n' | b'o' | b's' | b't' | b'z');
    if !can_start || !trimmed_value.bytes().any(|byte| byte.is_ascii_digit()) {
        return None;
    }
    infer_date_time_value(trimmed_value, date_order_id).or_else(|| infer_date_value(trimmed_value, date_order_id)).or_else(|| infer_time_value(trimmed_value))
}

/// Reads an ambiguous date as day first, for a column that has not settled its date order yet.
pub fn read_day_first_temporal_value(trimmed_value: &str) -> Option<TemporalResult> {
    try_parse_date_time(trimmed_value, Some(DateOrderId::DayFirst)).or_else(|| try_parse_date(trimmed_value, Some(DateOrderId::DayFirst)))
}

/// Reads a whole number written as a compact date or date-time, such as '20260101'. Its column decides whether it is
/// one, because a column of identifiers or amounts can hold a few numbers that happen to be valid dates.
pub fn read_compact_temporal_value(trimmed_value: &str) -> Option<TemporalResult> {
    try_parse_compact_date(trimmed_value).or_else(|| try_parse_compact_date_time(trimmed_value))
}

/// Says what a value read with a format shows about its column's day and month order. Only a day first format can have
/// been reached with a first number above 12, because the month first format comes first in the list.
pub fn determine_date_order_evidence(trimmed_value: &str, format: &str) -> Option<DateOrderEvidence> {
    if matches_leading_order(format, "dd", "MM") {
        return Some(DateOrderEvidence::Proven(DateOrderId::DayFirst));
    }
    if !matches_leading_order(format, "MM", "dd") {
        return None;
    }
    let second_number = trimmed_value.split(['/', '-']).nth(1).map_or(f64::NAN, js_number);
    Some(if second_number > 12.0 { DateOrderEvidence::Proven(DateOrderId::MonthFirst) } else { DateOrderEvidence::Ambiguous })
}

/// Describes how a value is written, in the terms of the pattern it matched, so '1/5/2024' is 'M/d/yyyy' where it
/// matched 'MM/dd/yyyy'. A value whose parts do not line up with the pattern's keeps the pattern.
pub fn describe_temporal_format(trimmed_value: &str, format: &str) -> String {
    let (between_texts, token_ids) = split_pattern(format);
    let part_lengths = measure_value_parts(trimmed_value);
    if part_lengths.len() != token_ids.len() {
        return format.to_string();
    }

    let mut description = String::with_capacity(format.len() + 4);
    description.push_str(between_texts[0]);
    for (index, token_id) in token_ids.iter().enumerate() {
        push_described_token(&mut description, token_id, part_lengths[index]);
        description.push_str(between_texts[index + 1]);
    }
    description
}

/// Turns an exact day first format into its month first twin, and the other way round, keeping how each part was
/// written: 'd/M/yyyy' and 'M/d/yyyy'. Any other format is left as it is.
pub fn swap_day_and_month_parts(format_id: &str) -> String {
    let bytes = format_id.as_bytes();
    let read_run = |start: usize| -> Option<(u8, usize)> {
        let letter = *bytes.get(start)?;
        if letter != b'M' && letter != b'd' {
            return None;
        }
        let length = bytes[start..].iter().take_while(|&&byte| byte == letter).count();
        if length > 2 { None } else { Some((letter, length)) }
    };
    let swapped = (|| {
        let (first_letter, first_length) = read_run(0)?;
        let separator = *bytes.get(first_length).filter(|&&byte| byte == b'/' || byte == b'-')?;
        let (second_letter, second_length) = read_run(first_length + 1)?;
        let rest_start = first_length + 1 + second_length;
        if !matches!(bytes.get(rest_start), Some(b'/' | b'-')) || first_letter == second_letter {
            return None;
        }
        let first = if first_letter == b'M' { "d" } else { "M" }.repeat(first_length);
        let second = if second_letter == b'M' { "d" } else { "M" }.repeat(second_length);
        Some(format!("{first}{}{second}{}", separator as char, &format_id[rest_start..]))
    })();
    swapped.unwrap_or_else(|| format_id.to_string())
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Date and Time

// Every date and time format holds a ':' except the compact ones, so a value without one is only tried against those.
fn infer_date_time_value(value: &str, date_order_id: Option<DateOrderId>) -> Option<TemporalResult> {
    if utf16_length(value) < 8 {
        return None;
    }
    if value.contains(':') { try_parse_date_time(value, date_order_id) } else { try_parse_compact_date_time(value) }
}

// The value is split once and compared with each format's segments, because splitting it again for every format made
// the audit of a large file take minutes. Which of its segments are delimiters is also found once, when a format first
// has as many segments.
fn try_parse_date_time(value: &str, date_order_id: Option<DateOrderId>) -> Option<TemporalResult> {
    let input_segments = split_date_time_segments(value);
    let format_configs = if date_order_id == Some(DateOrderId::DayFirst) { day_first_date_time_format_configs() } else { date_time_format_configs() };
    let mut input_delimiter_flags: Option<Vec<bool>> = None;
    for format_config in format_configs {
        if format_config.segments.len() != input_segments.len() {
            continue;
        }
        let flags = input_delimiter_flags.get_or_insert_with(|| input_segments.iter().map(|segment| segment.chars().all(is_date_time_delimiter)).collect());
        if let Some(result) = parse_with_format(format_config, &input_segments, flags, TemporalSubtype::DateTime) {
            return Some(result);
        }
    }
    None
}

// A numeric time zone, such as '+05:30', holds a ':' and can start with a '-', which are both delimiters. It is taken
// off the end before the value is split, so it stays one segment. The text before it is not trimmed, because a space
// before the time zone is a delimiter the format must have too.
fn split_date_time_segments(value: &str) -> Vec<&str> {
    let trimmed_value = trim(value);
    match find_numeric_time_zone(trimmed_value) {
        Some(time_zone) => {
            let mut segments = split_runs(&trimmed_value[..trimmed_value.len() - time_zone.len()], is_date_time_capture_delimiter);
            segments.push(time_zone);
            segments
        }
        None => normalize_time_zone_name_segments(split_runs(trimmed_value, is_date_time_capture_delimiter)),
    }
}

// A sign, two digits, then nothing, two more digits, or a ':' and two more digits.
fn find_numeric_time_zone(trimmed_value: &str) -> Option<&str> {
    let bytes = trimmed_value.as_bytes();
    for length in NUMERIC_TIME_ZONE_LENGTHS {
        if bytes.len() < length {
            continue;
        }
        let tail = &bytes[bytes.len() - length..];
        if tail[0] != b'+' && tail[0] != b'-' {
            continue;
        }
        let digits_are_valid = match length {
            6 => tail[3] == b':' && tail[1..3].iter().chain(&tail[4..]).all(u8::is_ascii_digit),
            _ => tail[1..].iter().all(u8::is_ascii_digit),
        };
        if digits_are_valid {
            return Some(&trimmed_value[trimmed_value.len() - length..]);
        }
    }
    None
}

// 'UTC' is split into its three letters, because 'T' is a delimiter, so they are joined again.
fn normalize_time_zone_name_segments(segments: Vec<&str>) -> Vec<&str> {
    let is_letter = |segment: Option<&&str>, letter: &str| segment.is_some_and(|segment| segment.eq_ignore_ascii_case(letter));
    if !segments.iter().any(|segment| segment.eq_ignore_ascii_case("U")) {
        return segments;
    }
    let mut normalized = Vec::with_capacity(segments.len());
    let mut index = 0;
    while index < segments.len() {
        if is_letter(segments.get(index), "U") && is_letter(segments.get(index + 1), "T") && is_letter(segments.get(index + 2), "C") {
            normalized.push("UTC");
            index += 3;
            continue;
        }
        normalized.push(segments[index]);
        index += 1;
    }
    normalized
}

// Compares the value's segments with the format's. Delimiters must be the same text, and each part must read as the
// format's part says.
fn parse_with_format(format_config: &'static FormatConfig, input_segments: &[&str], input_delimiter_flags: &[bool], subtype: TemporalSubtype) -> Option<TemporalResult> {
    let mut values = DateTimeValues::default();
    for (index, format_segment) in format_config.segments.iter().enumerate() {
        let input_segment = input_segments[index];
        let is_format_delimiter = format_config.delimiter_flags[index];
        if is_format_delimiter != input_delimiter_flags[index] {
            return None;
        }
        if is_format_delimiter {
            if format_segment != input_segment {
                return None;
            }
        } else if !apply_format_part(format_segment, input_segment, &mut values) {
            return None;
        }
    }

    let (year, month, day) = (values.year?, values.month?, values.day?);
    // JavaScript rolls a day past the end of its month into the next month, which the TypeScript turns away, so the day
    // must be one the month has.
    if !(MIN_DATE_YEAR..=MAX_DATE_YEAR).contains(&year) || day > f64::from(days_in_month(year as i64, month as u32 + 1)) {
        return None;
    }
    let day_count = days_from_civil(year as i64, month as u32 + 1, day as u32) as f64;
    let base_milliseconds = day_count * DAY_MILLISECONDS + ((values.hour * 60.0 + values.minute) * 60.0 + values.second) * 1000.0 + values.millisecond;
    if base_milliseconds.abs() > MAX_DATE_MILLISECONDS {
        return None;
    }
    let milliseconds = base_milliseconds - values.time_zone_offset * 60_000.0;
    Some(TemporalResult { format: &format_config.format, milliseconds: if milliseconds.abs() > MAX_DATE_MILLISECONDS { f64::NAN } else { milliseconds }, subtype })
}

// Reads one part of a value as its format's part says. False when it does not fit.
fn apply_format_part(format_part: &str, part: &str, values: &mut DateTimeValues) -> bool {
    match format_part {
        "yyyy" => {
            let year = js_number(part).trunc();
            if year.is_nan() || utf16_length(part) != 4 {
                return false;
            }
            values.year = Some(year);
        }
        "MM" => {
            let month = js_number(part).trunc();
            if !(1.0..=12.0).contains(&month) {
                return false;
            }
            values.month = Some(month - 1.0);
        }
        "MMM" => match parse_month_name(part) {
            Some(month) => values.month = Some(month),
            None => return false,
        },
        "dd" => {
            let day = js_number(part).trunc();
            if !(1.0..=31.0).contains(&day) {
                return false;
            }
            values.day = Some(day);
        }
        "HH" => {
            values.hour = js_number(part).trunc();
            if !(0.0..=23.0).contains(&values.hour) {
                return false;
            }
        }
        "mm" => {
            values.minute = js_number(part).trunc();
            if !(0.0..=59.0).contains(&values.minute) {
                return false;
            }
        }
        "ss" => {
            values.second = js_number(part).trunc();
            if !(0.0..=59.0).contains(&values.second) {
                return false;
            }
        }
        "SSS" => match read_milliseconds(part) {
            Some(millisecond) => values.millisecond = millisecond,
            None => return false,
        },
        "z" | "Z" => match parse_time_zone_offset(part) {
            Some(time_zone_offset) => values.time_zone_offset = time_zone_offset,
            None => return false,
        },
        _ => {}
    }
    true
}

// ── Date

fn infer_date_value(value: &str, date_order_id: Option<DateOrderId>) -> Option<TemporalResult> {
    if utf16_length(value) < 8 {
        return None;
    }
    try_parse_compact_date(value).or_else(|| try_parse_date(value, date_order_id))
}

// The value is split once and compared with each format's segments, as for a date and time.
fn try_parse_date(value: &str, date_order_id: Option<DateOrderId>) -> Option<TemporalResult> {
    let input_segments = split_runs(trim(value), is_date_delimiter);
    let format_configs = if date_order_id == Some(DateOrderId::DayFirst) { day_first_date_format_configs() } else { date_format_configs() };
    let mut input_delimiter_flags: Option<Vec<bool>> = None;
    for format_config in format_configs {
        if format_config.segments.len() != input_segments.len() {
            continue;
        }
        let flags = input_delimiter_flags.get_or_insert_with(|| input_segments.iter().map(|segment| segment.chars().all(is_date_delimiter)).collect());
        if let Some(result) = parse_with_format(format_config, &input_segments, flags, TemporalSubtype::Date) {
            return Some(result);
        }
    }
    None
}

// ── Compact

fn try_parse_compact_date(value: &str) -> Option<TemporalResult> {
    if value.len() != COMPACT_DATE_FORMAT.len() {
        return None;
    }
    let milliseconds = construct_compact_date(value.as_bytes(), None)?;
    Some(TemporalResult { format: COMPACT_DATE_FORMAT, milliseconds, subtype: TemporalSubtype::Date })
}

// A value with no time zone is taken as UTC, as 'Z' says, so both read the same.
fn try_parse_compact_date_time(value: &str) -> Option<TemporalResult> {
    let bytes = value.as_bytes();
    let (format, time_index) = match bytes.len() {
        14 => ("yyyyMMddHHmmss", 8),
        15 if bytes[8] == b'T' => ("yyyyMMddTHHmmss", 9),
        16 if bytes[8] == b'T' && bytes[15] == b'Z' => ("yyyyMMddTHHmmssZ", 9),
        _ => return None,
    };
    let milliseconds = construct_compact_date(bytes, Some(time_index))?;
    Some(TemporalResult { format, milliseconds, subtype: TemporalSubtype::DateTime })
}

// Read digit by digit, because the audit tries every whole number of the right length.
fn construct_compact_date(bytes: &[u8], time_index: Option<usize>) -> Option<f64> {
    let year = read_digits(bytes, 0, 4)?;
    let month = read_digits(bytes, 4, 2)?;
    let day = read_digits(bytes, 6, 2)?;
    if !(COMPACT_MIN_YEAR..=COMPACT_MAX_YEAR).contains(&year) || !(1..=12).contains(&month) || day < 1 {
        return None;
    }

    let (hour, minute, second) = match time_index {
        Some(index) => (read_digits(bytes, index, 2)?, read_digits(bytes, index + 2, 2)?, read_digits(bytes, index + 4, 2)?),
        None => (0, 0, 0),
    };
    if hour > 23 || minute > 59 || second > 59 || day > i64::from(days_in_month(year, month as u32)) {
        return None; // A day past the end of its month, such as '20260230', rolls into the next month.
    }
    Some(days_from_civil(year, month as u32, day as u32) as f64 * DAY_MILLISECONDS + ((hour * 60 + minute) * 60 + second) as f64 * 1000.0)
}

// The number the digits make, or none when any character is not a digit.
fn read_digits(bytes: &[u8], start_index: usize, digit_count: usize) -> Option<i64> {
    let mut number = 0;
    for &byte in bytes.get(start_index..start_index + digit_count)? {
        if !byte.is_ascii_digit() {
            return None;
        }
        number = number * 10 + i64::from(byte - b'0');
    }
    Some(number)
}

// ── Time

// Every time format holds a ':', so a value without one is not tried against them.
fn infer_time_value(value: &str) -> Option<TemporalResult> {
    if utf16_length(value) < 3 || !value.contains(':') { None } else { try_parse_time(value) }
}

// The value is split once, with and without a trailing 'Z', and compared with each format's parts.
fn try_parse_time(value: &str) -> Option<TemporalResult> {
    let working_input = trim(value);
    let plain_parts = split_time_parts(working_input);
    let zulu_parts = if working_input.ends_with(['Z', 'z']) {
        let mut parts = split_time_parts(trim_end(&working_input[..working_input.len() - 1]));
        parts.push(&working_input[working_input.len() - 1..]);
        Some(parts)
    } else {
        None
    };

    for time_format_config in time_format_configs() {
        let parts = if time_format_config.is_trailing_zulu_expected { zulu_parts.as_ref() } else { Some(&plain_parts) };
        let Some(parts) = parts.filter(|parts| (2..=5).contains(&parts.len())) else {
            continue;
        };
        if let Some(result) = parse_with_time_format(time_format_config, parts) {
            return Some(result);
        }
    }
    None
}

// A time and what follows a single space after it, such as 'AM' or a time zone. Two spaces are not a time.
fn split_time_parts(working_input: &str) -> Vec<&str> {
    let mut segments = working_input.split(' ');
    let (Some(first_segment), second_segment, None) = (segments.next(), segments.next(), segments.next()) else {
        return Vec::new();
    };
    let Some(second_segment) = second_segment else {
        return split_seconds(first_segment.split(':').collect());
    };
    let is_time_delimiter = |character: char| is_whitespace(character) || matches!(character, ':' | 'T' | 'Z');
    let mut time_components = split_seconds(trim(first_segment).split(is_time_delimiter).filter(|component| !component.is_empty()).collect());
    time_components.push(second_segment);
    time_components
}

// Seconds with milliseconds, such as '12.123', are one part after the split on ':', and the formats hold them as two.
fn split_seconds(time_components: Vec<&str>) -> Vec<&str> {
    if time_components.len() != 3 || !time_components[2].contains('.') {
        return time_components;
    }
    let mut parts = vec![time_components[0], time_components[1]];
    parts.extend(time_components[2].split('.'));
    parts
}

fn parse_with_time_format(time_format_config: &TimeFormatConfig, parts: &[&str]) -> Option<TemporalResult> {
    if parts.len() != time_format_config.format_parts.len() {
        return None; // A format with parts left over is not the value's format.
    }
    let (mut hour, mut minute, mut second, mut millisecond, mut time_zone_offset) = (None, None, 0.0, 0.0, 0.0);
    let mut is_afternoon = None;
    for (format_part, part) in time_format_config.format_parts.iter().zip(parts) {
        let is_short_number = part.len() <= 2 && is_ascii_digits(part);
        match *format_part {
            "HH" => hour = Some(part.parse::<f64>().ok().filter(|hour| is_short_number && *hour <= 23.0)?),
            "hh" => hour = Some(part.parse::<f64>().ok().filter(|hour| is_short_number && (1.0..=12.0).contains(hour))?),
            "mm" => minute = Some(part.parse::<f64>().ok().filter(|_| part.len() == 2 && is_ascii_digits(part) && part.as_bytes()[0] <= b'5')?),
            "ss" => second = part.parse::<f64>().ok().filter(|second| is_short_number && *second <= 59.0)?,
            "SSS" => millisecond = read_milliseconds(part)?,
            "a" => is_afternoon = Some(parse_afternoon(part)?),
            _ => time_zone_offset = parse_time_zone_offset(part)?,
        }
    }

    let mut hour = hour?;
    match is_afternoon {
        Some(false) if hour == 12.0 => hour = 0.0,
        Some(true) if hour != 12.0 => hour += 12.0,
        _ => {}
    }
    let base_milliseconds = ((hour * 60.0 + minute?) * 60.0 + second) * 1000.0 + millisecond;
    Some(TemporalResult { format: time_format_config.format, milliseconds: base_milliseconds - time_zone_offset * 60_000.0, subtype: TemporalSubtype::Time })
}

// ── Parts

// The digits after the seconds are a fraction of a second, so '.5' is 500 milliseconds. Digits past the third are
// dropped, because a stored value holds whole milliseconds.
fn read_milliseconds(part: &str) -> Option<f64> {
    if !is_ascii_digits(part) {
        return None;
    }
    let mut milliseconds = 0.0;
    for index in 0..3 {
        milliseconds = milliseconds * 10.0 + part.as_bytes().get(index).map_or(0.0, |&byte| f64::from(byte - b'0'));
    }
    Some(milliseconds)
}

// True for PM and false for AM, however each is written.
fn parse_afternoon(part: &str) -> Option<bool> {
    let is_any = |words: [&str; 3]| words.iter().any(|word| part.eq_ignore_ascii_case(word));
    if is_any(["AM", "A", "A.M."]) {
        return Some(false);
    }
    if is_any(["PM", "P", "P.M."]) { Some(true) } else { None }
}

// The month from 0, by the first three letters of its name, whatever their case.
fn parse_month_name(part: &str) -> Option<f64> {
    let name = part.as_bytes().get(..SHORT_MONTH_NAME_LENGTH)?;
    MONTH_NAMES.iter().position(|month_name| name.eq_ignore_ascii_case(month_name.as_bytes())).map(|index| index as f64)
}

// In minutes. 'Z' and 'UTC' are none. Otherwise a sign, two digits of hours, an optional ':' and optional two digits of
// minutes.
fn parse_time_zone_offset(part: &str) -> Option<f64> {
    let trimmed_part = trim(part);
    if trimmed_part == "Z" || trimmed_part == "z" || trimmed_part.eq_ignore_ascii_case("UTC") {
        return Some(0.0);
    }
    let bytes = trimmed_part.as_bytes();
    let sign = match bytes.first()? {
        b'+' => 1.0,
        b'-' => -1.0,
        _ => return None,
    };
    let read_pair = |start: usize| -> Option<f64> {
        let pair = bytes.get(start..start + 2).filter(|pair| pair.iter().all(u8::is_ascii_digit))?;
        Some(f64::from(pair[0] - b'0') * 10.0 + f64::from(pair[1] - b'0'))
    };
    let hours = read_pair(1)?;
    let minutes_start = if bytes.get(3) == Some(&b':') { 4 } else { 3 };
    let minutes = if bytes.len() == minutes_start { 0.0 } else { read_pair(minutes_start).filter(|_| bytes.len() == minutes_start + 2)? };
    Some(sign * (hours * 60.0 + minutes))
}

// ── Splitting

fn is_date_delimiter(character: char) -> bool {
    is_whitespace(character) || matches!(character, '/' | '-' | '.')
}

fn is_date_time_delimiter(character: char) -> bool {
    is_date_delimiter(character) || matches!(character, ':' | 'T')
}

// A 'Z' also ends a part, but is a part itself, not a delimiter.
fn is_date_time_capture_delimiter(character: char) -> bool {
    is_date_time_delimiter(character) || character == 'Z'
}

// Splits text into its parts and the delimiters between them, both kept.
fn split_runs(text: &str, is_delimiter: fn(char) -> bool) -> Vec<&str> {
    let mut runs = Vec::with_capacity(16);
    let mut run_start = 0;
    let mut run_is_delimiter = None;
    for (index, character) in text.char_indices() {
        let character_is_delimiter = is_delimiter(character);
        if run_is_delimiter.is_some_and(|run_is_delimiter| run_is_delimiter != character_is_delimiter) {
            runs.push(&text[run_start..index]);
            run_start = index;
        }
        run_is_delimiter = Some(character_is_delimiter);
    }
    if run_start < text.len() {
        runs.push(&text[run_start..]);
    }
    runs
}

// ── Formats ─ Each list is split once, not for every value.

fn construct_format_configs(formats: impl Iterator<Item = String>, is_capture_delimiter: fn(char) -> bool, is_delimiter: fn(char) -> bool) -> Vec<FormatConfig> {
    formats
        .map(|format| {
            let segments: Vec<String> = split_runs(trim(&format), is_capture_delimiter).into_iter().map(str::to_string).collect();
            FormatConfig { delimiter_flags: segments.iter().map(|segment| segment.chars().all(is_delimiter)).collect(), format, segments }
        })
        .collect()
}

fn date_time_format_configs() -> &'static [FormatConfig] {
    static CONFIGS: OnceLock<Vec<FormatConfig>> = OnceLock::new();
    CONFIGS.get_or_init(|| construct_format_configs(DATE_TIME_FORMATS.iter().map(|format| format.to_string()), is_date_time_capture_delimiter, is_date_time_delimiter))
}

// The first format that fits wins, so this order reads an ambiguous value day first.
fn day_first_date_time_format_configs() -> &'static [FormatConfig] {
    static CONFIGS: OnceLock<Vec<FormatConfig>> = OnceLock::new();
    CONFIGS.get_or_init(|| construct_format_configs(DATE_TIME_FORMATS.iter().map(|format| swap_day_and_month(format)), is_date_time_capture_delimiter, is_date_time_delimiter))
}

fn date_format_configs() -> &'static [FormatConfig] {
    static CONFIGS: OnceLock<Vec<FormatConfig>> = OnceLock::new();
    CONFIGS.get_or_init(|| construct_format_configs(DATE_FORMATS.iter().map(|format| format.to_string()), is_date_delimiter, is_date_delimiter))
}

fn day_first_date_format_configs() -> &'static [FormatConfig] {
    static CONFIGS: OnceLock<Vec<FormatConfig>> = OnceLock::new();
    CONFIGS.get_or_init(|| construct_format_configs(DATE_FORMATS.iter().map(|format| swap_day_and_month(format)), is_date_delimiter, is_date_delimiter))
}

fn time_format_configs() -> &'static [TimeFormatConfig] {
    static CONFIGS: OnceLock<Vec<TimeFormatConfig>> = OnceLock::new();
    CONFIGS.get_or_init(|| {
        let is_time_format_delimiter = |character: char| is_whitespace(character) || matches!(character, ':' | '.' | 'T' | 'Z');
        TIME_FORMATS
            .iter()
            .map(|&format| {
                let is_trailing_zulu_expected = format.ends_with('Z');
                let mut format_parts: Vec<&'static str> = format.split(is_time_format_delimiter).filter(|part| !part.is_empty()).collect();
                if is_trailing_zulu_expected {
                    format_parts.push("Z");
                }
                TimeFormatConfig { format, format_parts, is_trailing_zulu_expected }
            })
            .collect()
    })
}

// Whether a format opens with the two parts in this order, with the same '/' or '-' after each.
fn matches_leading_order(format: &str, first: &str, second: &str) -> bool {
    let bytes = format.as_bytes();
    bytes.len() >= 6 && &bytes[..2] == first.as_bytes() && (bytes[2] == b'/' || bytes[2] == b'-') && &bytes[3..5] == second.as_bytes() && bytes[5] == bytes[2]
}

// Turns a day first format into its month first twin, and the other way round. Any other format is left as it is.
fn swap_day_and_month(format: &str) -> String {
    let is_month_first = matches_leading_order(format, "MM", "dd");
    if !is_month_first && !matches_leading_order(format, "dd", "MM") {
        return format.to_string();
    }
    let separator = &format[2..3];
    let opening = if is_month_first { format!("dd{separator}MM") } else { format!("MM{separator}dd") };
    format!("{opening}{}", &format[5..])
}

// ── Exact Formats ─ The pattern a value matched names its parts, but not how each was written. 'M' is a month written
// with one digit, 'MM' one with two, 'MMM' a short month name and 'MMMM' a long one. Days and hours follow the same
// rule. Each value is described as it is written, so a column of unpadded dates also lists 'MM/dd' for '12/25'.

// A pattern's parts, each a run of one letter, and the text before, between and after them.
fn split_pattern(format: &str) -> (Vec<&str>, Vec<&str>) {
    let bytes = format.as_bytes();
    let mut between_texts = Vec::with_capacity(10);
    let mut token_ids = Vec::with_capacity(9);
    let mut between_start = 0;
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_alphabetic() {
            index += 1;
            continue;
        }
        let token_start = index;
        while index < bytes.len() && bytes[index] == bytes[token_start] {
            index += 1;
        }
        between_texts.push(&format[between_start..token_start]);
        token_ids.push(&format[token_start..index]);
        between_start = index;
    }
    between_texts.push(&format[between_start..]);
    (between_texts, token_ids)
}

// The length of each run of digits or letters in the value, in order.
fn measure_value_parts(trimmed_value: &str) -> Vec<usize> {
    let mut part_lengths = Vec::with_capacity(9);
    let mut run_kind = 0; // No kind, a digit or a letter.
    let mut run_length = 0;
    for character in trimmed_value.chars() {
        let character_kind = classify_part_character(character);
        if character_kind == run_kind && character_kind != 0 {
            run_length += 1;
            continue;
        }
        if run_kind != 0 {
            part_lengths.push(run_length);
        }
        run_kind = character_kind;
        run_length = 1;
    }
    if run_kind != 0 {
        part_lengths.push(run_length);
    }
    part_lengths
}

// 1 for a digit, 2 for a letter and 0 for anything else. Only an ASCII digit is a digit here, and outside ASCII a
// letter is a character with an upper and a lower case.
fn classify_part_character(character: char) -> u8 {
    if character.is_ascii_digit() {
        return 1;
    }
    match classify_character(character) {
        CharacterClass::LowerLetter | CharacterClass::UpperLetter => 2,
        _ => 0,
    }
}

// A month, day or hour is written with one digit when the value has one.
fn push_described_token(description: &mut String, token_id: &str, part_length: usize) {
    match token_id {
        "MM" | "dd" | "HH" | "hh" if part_length == 1 => description.push_str(&token_id[..1]),
        "MMM" if part_length > SHORT_MONTH_NAME_LENGTH => description.push_str("MMMM"),
        "SSS" => (0..part_length).for_each(|_| description.push('S')),
        _ => description.push_str(token_id),
    }
}

// ── Calendar ─ JavaScript's dates count days in the Gregorian calendar, before as well as after it was adopted.

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

// Days from 1 January 1970 to a date, by counting from 1 March of year 0, after which a leap day ends each year.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year.rem_euclid(400);
    let shifted_month = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
