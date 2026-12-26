//! Numeric inference, as `numericInference.ts` does it. `read_number` reads a value in six steps, and everything else
//! here is one of those steps or a thin caller of it.

use std::borrow::Cow;

use super::currency_names::{CURRENCY_SYMBOLS, MAX_CURRENCY_NAME_LENGTH, find_currency_name};
use super::javascript::floor_log10;
use super::{DecimalSeparatorId, FormatId, MAX_SAFE_INTEGER, TypeKey, is_ascii_digits, is_safe_integer, is_whitespace, trim, trim_end, trim_start};

// ── Types ────────────────────────────────────────────────────────────────────────────────────────────────────────────

/// A number as JavaScript holds it: a float, or a whole number too large to be exact as one, which is a 64-bit
/// integer. A whole number beyond 64 bits is not a number at all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumericValue {
    BigInt(i64),
    Number(f64),
}

impl NumericValue {
    pub fn as_f64(self) -> f64 {
        match self {
            NumericValue::BigInt(value) => value as f64,
            NumericValue::Number(value) => value,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UnitsId {
    Currency,
    Percentage,
    Plain,
}

impl UnitsId {
    pub fn as_str(self) -> &'static str {
        match self {
            UnitsId::Currency => "currency",
            UnitsId::Percentage => "percentage",
            UnitsId::Plain => "plain",
        }
    }
}

/// The counts are floats, as in JavaScript, because an exponent can make them larger than any whole number type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumericMeasure {
    pub decimal_places: f64,
    pub numeric_value: NumericValue,
    pub whole_digit_count: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumericClassification {
    pub ambiguous_separator_id: Option<DecimalSeparatorId>, // The separator that could be either, for a value its column must settle.
    pub currency_symbol_id: Option<&'static str>,
    pub decimal_separator_id: Option<DecimalSeparatorId>, // The separator the value proves is the decimal one.
    pub format_id: FormatId,
    pub has_leading_zero: bool, // A whole number written with a leading zero, as an identifier such as '007' is.
    pub is_ambiguous: bool,
    pub is_scientific: bool,
    pub numeric_measure: NumericMeasure,
    pub type_key: TypeKey,
    pub units_id: UnitsId,
}

// Everything known about a value read as a number, from how it is written to what it is worth.
struct NumberReading<'a> {
    currency_symbol_id: Option<&'static str>,
    decimal_separator: Option<char>,
    fraction_digit_count: usize,
    grouping_character: Option<char>,
    has_brackets: bool,
    has_fraction: bool,
    has_trailing_minus: bool,
    is_currency_suffix: bool,
    is_percentage_prefix: bool,
    is_plain: bool, // Only digits, with at most a sign and a '.', so how it is written is known from its lengths.
    is_scientific: bool,
    is_separator_ambiguous: bool, // A lone separator that could be either, as in '1,234'. Read as decimal unless the column says otherwise.
    normalized_number: Cow<'a, str>, // ASCII digits, an optional sign, a '.' as the decimal point, no grouping and an optional exponent.
    written_number: Cow<'a, str>, // The number as written, without its sign or decoration, such as '1 234,5'.
    numeric_value: NumericValue, // A percentage is stored as a fraction, so '50%' is 0.5.
    units_id: UnitsId,
}

// A value with its brackets, trailing minus, percent and currency taken off. A leading sign stays in the body.
struct NumberDecoration {
    body: String,
    currency_symbol_id: Option<&'static str>,
    has_brackets: bool,
    has_trailing_minus: bool,
    is_currency_suffix: bool,
    is_percentage_prefix: bool,
    units_id: UnitsId,
}

// A currency name or symbol, and the text left around it.
struct NumberCurrency {
    body: String,
    currency_symbol_id: &'static str,
    is_currency_suffix: bool,
}

// How the separators in a number's digits were read.
struct NumberSeparators {
    decimal_separator: Option<char>,
    fraction_digit_count: usize,
    grouping_character: Option<char>,
    has_fraction: bool,
    is_separator_ambiguous: bool,
    magnitude: String, // The digits alone, with a '.' as the decimal point.
}

// ── Constants ────────────────────────────────────────────────────────────────────────────────────────────────────────

const DECIMAL_SEPARATORS: [char; 3] = ['.', ',', '٫'];
const GROUPING_CHARACTERS: [char; 5] = ['\'', '’', ',', '.', '٬'];
const MINUS_SIGN: char = '\u{2212}';

// The first digit of each script whose ten digits are translated to ASCII: Arabic-Indic, Extended Arabic-Indic,
// Devanagari, Bengali, Gurmukhi, Gujarati, Odia, Tamil, Telugu, Kannada, Malayalam, Thai, Lao, Tibetan, Myanmar,
// Myanmar Shan, Khmer, Mongolian and Fullwidth.
const DIGIT_SCRIPT_STARTS: [u32; 19] =
    [0x0660, 0x06F0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6, 0x0D66, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0xFF10];

const MAX_KEPT_FORMAT_LENGTH: usize = 64; // A plain number written no longer than this has its format from its lengths alone.
const MAX_BIGINT_SAFE_LENGTH: usize = 15; // Text this short always fits a safe integer, so the number needs no check as a 64-bit integer.
const MAX_PLAIN_NUMBER_LENGTH: usize = 15; // A longer whole number can need a 64-bit integer, which only the other steps give.
const MAX_EXPONENT_TEXT: f64 = 1e21; // From here JavaScript writes a number with an exponent of its own, which no number can then be read from.

// ── Actions ──────────────────────────────────────────────────────────────────────────────────────────────────────────

/// Says what kind of number a value is, for counting. None when the value is not a number.
pub fn classify_numeric_value(trimmed_value: &str) -> Option<NumericClassification> {
    let reading = read_number(trimmed_value, None)?;
    let ambiguous_separator_id = if reading.is_separator_ambiguous { reading.decimal_separator.and_then(DecimalSeparatorId::from_char) } else { None }; // Only '.' and ',' are ever ambiguous.
    Some(NumericClassification {
        ambiguous_separator_id,
        currency_symbol_id: reading.currency_symbol_id,
        decimal_separator_id: determine_proven_decimal_separator(&reading),
        format_id: build_number_format_id(&reading),
        has_leading_zero: !reading.has_fraction && !reading.is_scientific && has_leading_zero(&reading.normalized_number),
        is_ambiguous: reading.is_separator_ambiguous,
        is_scientific: reading.is_scientific,
        numeric_measure: construct_numeric_measure(&reading),
        type_key: determine_number_type_key(&reading),
        units_id: reading.units_id,
    })
}

/// Reads only a value's units: its currency as written, if it has one, and whether it is a percentage. None when the
/// value is not a number.
pub fn read_numeric_units(trimmed_value: &str) -> Option<(Option<&'static str>, UnitsId)> {
    read_number(trimmed_value, None).map(|reading| (reading.currency_symbol_id, reading.units_id))
}

/// Measures a value as one reading of its separator would have it, for a column that has not settled which yet.
pub fn measure_numeric_value(trimmed_value: &str, decimal_separator_id: DecimalSeparatorId) -> Option<NumericMeasure> {
    read_number(trimmed_value, Some(decimal_separator_id)).map(|reading| construct_numeric_measure(&reading))
}

/// Reads a value as the number it is, in a column known to be numeric. A column of whole numbers is stored as whole
/// numbers, so a value with a fraction, which only a partial audit can miss, does not fit it.
pub fn convert_numeric_value(trimmed_value: &str, decimal_separator_id: Option<DecimalSeparatorId>, is_whole_number_column: bool) -> Option<NumericValue> {
    let numeric_value = match read_plain_number_value(trimmed_value) {
        Some(number) => NumericValue::Number(number),
        None => read_number(trimmed_value, decimal_separator_id)?.numeric_value,
    };
    let is_unfit = is_whole_number_column && matches!(numeric_value, NumericValue::Number(number) if !is_safe_integer(number));
    if is_unfit { None } else { Some(numeric_value) }
}

// ── Helpers ──────────────────────────────────────────────────────────────────────────────────────────────────────────

// ── Reading ─ The six steps. 'decimal_separator_id' settles a separator that could be either, when the column's values
// have shown which it is.
fn read_number(trimmed_value: &str, decimal_separator_id: Option<DecimalSeparatorId>) -> Option<NumberReading<'_>> {
    if let Some(plain_reading) = read_plain_number(trimmed_value, decimal_separator_id) {
        return Some(plain_reading); // Step 1.
    }

    // Text is turned away here, so this stays cheap. Only a value with a digit and letters can be a currency in
    // letters.
    let has_non_numeric_character = trimmed_value.chars().any(|character| !is_number_class_character(character));
    let named_currency = if has_non_numeric_character && trimmed_value.chars().any(is_any_script_digit) { split_named_currency(trimmed_value) } else { None };
    let number_text = named_currency.as_ref().map_or(trimmed_value, |currency| currency.body.as_str());
    if has_non_numeric_character && (named_currency.is_none() || number_text.chars().any(|character| !is_number_class_character(character))) {
        return None;
    }

    let decoration = remove_decoration(&normalize_number_characters(number_text), named_currency.as_ref()); // Step 2.
    let (compact_text, has_space_grouping, written_text) = compact_number_text(&decoration.body); // Step 3.
    if !has_only_number_characters(&compact_text) {
        return None;
    }

    let sign_text = if compact_text.starts_with(['+', '-']) { &compact_text[..1] } else { "" };
    let (mantissa, exponent_text) = split_exponent(&compact_text[sign_text.len()..])?; // Step 4.
    let separators = read_separators(mantissa, decimal_separator_id)?; // Step 5.

    let normalized_number = format!("{sign_text}{}{exponent_text}", separators.magnitude);
    let is_percentage = decoration.units_id == UnitsId::Percentage;
    let numeric_value =
        if is_percentage { convert_normalized_number(&shift_decimal_point(&normalized_number), true) } else { convert_normalized_number(&normalized_number, separators.has_fraction) }?; // Step 6.

    Some(NumberReading {
        currency_symbol_id: decoration.currency_symbol_id,
        decimal_separator: separators.decimal_separator,
        fraction_digit_count: separators.fraction_digit_count,
        grouping_character: if has_space_grouping { Some(' ') } else { separators.grouping_character },
        has_brackets: decoration.has_brackets,
        has_fraction: separators.has_fraction,
        has_trailing_minus: decoration.has_trailing_minus,
        is_currency_suffix: decoration.is_currency_suffix,
        is_percentage_prefix: decoration.is_percentage_prefix,
        is_plain: false,
        is_scientific: !exponent_text.is_empty(),
        is_separator_ambiguous: separators.is_separator_ambiguous,
        normalized_number: Cow::Owned(normalized_number),
        written_number: Cow::Owned(written_text),
        numeric_value,
        units_id: decoration.units_id,
    })
}

// ── Step 1: Plain Numbers ─ Most numbers are only digits, so they skip the other steps, which read them the same way
// but many times slower. It takes a sign, digits, one '.' or ',' with digits both sides, and an exponent. A decimal of
// any length is read here, because a long one, such as '14.254177627300376', is common in data. Anything else, such as
// a currency, a space or a second separator, takes the other steps. Read as bytes, because any byte outside ASCII
// turns the value away.
fn read_plain_number(trimmed_value: &str, decimal_separator_id: Option<DecimalSeparatorId>) -> Option<NumberReading<'_>> {
    let bytes = trimmed_value.as_bytes();
    let length = bytes.len();
    if length == 0 {
        return None;
    }

    let digits_start = count_sign_characters(trimmed_value);
    let mut separator_index = None;
    let mut exponent_index = None;
    for index in digits_start..length {
        let byte = bytes[index];
        if byte.is_ascii_digit() {
            continue;
        }
        if index == digits_start {
            return None;
        }
        if (byte == b'e' || byte == b'E') && has_exponent_digits(bytes, index + 1) {
            exponent_index = Some(index);
            break;
        }
        if separator_index.is_some() || (byte != b'.' && byte != b',') {
            return None;
        }
        separator_index = Some(index);
    }
    if length == digits_start {
        return None;
    }

    let mantissa_end = exponent_index.unwrap_or(length);
    let separator_digit_count = separator_index.map_or(0, |index| mantissa_end - index - 1);
    if separator_index.is_some() && separator_digit_count == 0 {
        return None; // '5.' is how some exports write a whole number.
    }
    let is_point = separator_index.is_some_and(|index| bytes[index] == b'.');
    if exponent_index.is_some() || (separator_index.is_some() && (!is_point || separator_digit_count == 3)) {
        return read_separated_number(trimmed_value, decimal_separator_id, digits_start, separator_index, exponent_index);
    }

    let has_fraction = separator_index.is_some();
    if !has_fraction && length > MAX_PLAIN_NUMBER_LENGTH {
        return None;
    }
    let numeric_value = trimmed_value.parse::<f64>().ok().filter(|value| value.is_finite())?; // Too large to be a number, which the other steps turn away.
    Some(NumberReading {
        currency_symbol_id: None,
        decimal_separator: if has_fraction { Some('.') } else { None },
        fraction_digit_count: separator_digit_count,
        grouping_character: None,
        has_brackets: false,
        has_fraction,
        has_trailing_minus: false,
        is_currency_suffix: false,
        is_percentage_prefix: false,
        is_plain: true,
        is_scientific: false,
        is_separator_ambiguous: false,
        normalized_number: Cow::Borrowed(trimmed_value),
        written_number: Cow::Borrowed(&trimmed_value[digits_start..]),
        numeric_value: NumericValue::Number(numeric_value),
        units_id: UnitsId::Plain,
    })
}

// The value of the plainest numbers alone: a sign, digits, and a '.' with digits both sides, but not three after it,
// which could be a thousands group. Most numbers of a file are written this way, and a load needs only their value, so
// this spares it the rest of a reading. Any other value is None, and takes 'read_number', which reads these the same
// way.
fn read_plain_number_value(trimmed_value: &str) -> Option<f64> {
    let bytes = trimmed_value.as_bytes();
    let length = bytes.len();
    let digits_start = count_sign_characters(trimmed_value);
    if length == digits_start {
        return None;
    }
    let mut point_index = None;
    for (index, byte) in bytes.iter().enumerate().skip(digits_start) {
        if byte.is_ascii_digit() {
            continue;
        }
        if *byte != b'.' || point_index.is_some() || index == digits_start {
            return None;
        }
        point_index = Some(index);
    }
    let fraction_digit_count = point_index.map(|index| length - index - 1);
    if matches!(fraction_digit_count, Some(0 | 3)) || (point_index.is_none() && length > MAX_PLAIN_NUMBER_LENGTH) {
        return None;
    }
    trimmed_value.parse::<f64>().ok().filter(|value| value.is_finite())
}

// An optional sign, then digits to the end of the text.
fn has_exponent_digits(bytes: &[u8], start_index: usize) -> bool {
    let digits_start = if matches!(bytes.get(start_index), Some(b'+' | b'-')) { start_index + 1 } else { start_index };
    digits_start < bytes.len() && bytes[digits_start..].iter().all(u8::is_ascii_digit)
}

// A plain number that needs more than its digits read: one with an exponent, a ',', or three digits after its
// separator. Three digits after a lone separator could be a thousands group, as in '1,234', unless more than three
// digits or a zero come before it. Such a number reads as a decimal, and is marked for its column to settle, unless
// 'decimal_separator_id' says the separator is the other one, which makes it a whole number. The other steps read all
// of these the same way.
fn read_separated_number(
    trimmed_value: &str,
    decimal_separator_id: Option<DecimalSeparatorId>,
    digits_start: usize,
    separator_index: Option<usize>,
    exponent_index: Option<usize>,
) -> Option<NumberReading<'_>> {
    let is_scientific = exponent_index.is_some();
    let mantissa_end = exponent_index.unwrap_or(trimmed_value.len());
    let separator = separator_index.map(|index| trimmed_value.as_bytes()[index] as char);
    let whole_text = &trimmed_value[digits_start..separator_index.unwrap_or(mantissa_end)];
    let separated_text = separator_index.map_or("", |index| &trimmed_value[index + 1..mantissa_end]);
    let is_thousands_shape = separated_text.len() == 3 && whole_text.len() <= 3 && !whole_text.starts_with('0');
    let is_grouped = is_thousands_shape && decimal_separator_id.is_some_and(|separator_id| Some(separator_id.as_char()) != separator);
    let has_fraction = separator.is_some() && !is_grouped;

    let point = if has_fraction { "." } else { "" };
    let (exponent_mark, exponent_digits) = exponent_index.map_or(("", ""), |index| ("e", &trimmed_value[index + 1..]));
    // Joined a part at a time, because 'format!' is several times slower and this runs for every such value of a file.
    let mut normalized_number = String::with_capacity(trimmed_value.len());
    for part in [&trimmed_value[..digits_start], whole_text, point, separated_text, exponent_mark, exponent_digits] {
        normalized_number.push_str(part);
    }
    let numeric_value = normalized_number.parse::<f64>().ok().filter(|value| value.is_finite())?; // Too large to be a number, which the other steps turn away.
    Some(NumberReading {
        currency_symbol_id: None,
        decimal_separator: if has_fraction { separator } else { None },
        fraction_digit_count: if has_fraction { separated_text.len() } else { 0 },
        grouping_character: if is_grouped { separator } else { None },
        has_brackets: false,
        has_fraction,
        has_trailing_minus: false,
        is_currency_suffix: false,
        is_percentage_prefix: false,
        is_plain: has_fraction && separator == Some('.') && !is_scientific,
        is_scientific,
        is_separator_ambiguous: is_thousands_shape && !is_grouped,
        normalized_number: Cow::Owned(normalized_number),
        written_number: Cow::Borrowed(&trimmed_value[digits_start..]),
        numeric_value: NumericValue::Number(numeric_value),
        units_id: UnitsId::Plain,
    })
}

// Any character a number can hold, so that text is turned away at once rather than taken through every step. The
// TypeScript matches these without regard to case, which adds 'E' and the capital of 'ƒ'.
fn is_number_class_character(character: char) -> bool {
    if character.is_ascii() {
        return character.is_ascii_digit() || matches!(character, '\t'..='\r' | ' ' | '+' | '-' | 'e' | 'E' | '(' | ')' | '%' | '.' | ',' | '\'' | '$');
    }
    is_whitespace(character)
        || replace_character(character).is_some()
        || matches!(character, '٫' | '’' | '٬' | 'Ƒ')
        || is_currency_symbol_character(character)
        || find_digit_script_start(character).is_some()
}

fn is_currency_symbol_character(character: char) -> bool {
    let mut buffer = [0; 4];
    let text: &str = character.encode_utf8(&mut buffer);
    CURRENCY_SYMBOLS.contains(&text)
}

fn is_any_script_digit(character: char) -> bool {
    character.is_ascii_digit() || find_digit_script_start(character).is_some()
}

fn find_digit_script_start(character: char) -> Option<u32> {
    let code_point = character as u32;
    if code_point < DIGIT_SCRIPT_STARTS[0] {
        return None;
    }
    DIGIT_SCRIPT_STARTS.iter().copied().find(|&start| code_point >= start && code_point <= start + 9)
}

// ── Step 2: Decoration ─ Accounting negatives first, because a bracket or trailing minus can wrap a percentage or
// currency. A bracket can also sit inside them, as in '$(5.00)'. A currency written in letters comes off before any of
// this, because its letters would otherwise turn the value away as text.
fn remove_decoration(normalized_text: &str, named_currency: Option<&NumberCurrency>) -> NumberDecoration {
    let (has_brackets, has_trailing_minus, signed_text) = convert_accounting_negative(normalized_text);
    let decoration = NumberDecoration {
        body: signed_text.to_string(),
        currency_symbol_id: None,
        has_brackets,
        has_trailing_minus,
        is_currency_suffix: false,
        is_percentage_prefix: false,
        units_id: UnitsId::Plain,
    };

    // A value with a currency as well as a percent sign is neither, so it is left as text.
    if let Some((body, is_percentage_prefix)) = extract_percentage(&signed_text) {
        if named_currency.is_some() || extract_currency(&body).is_some() {
            return NumberDecoration { body: String::new(), ..decoration };
        }
        return wrap_inner_brackets(NumberDecoration { body, is_percentage_prefix, units_id: UnitsId::Percentage, ..decoration });
    }

    if let Some(currency) = extract_currency(&signed_text) {
        return wrap_inner_brackets(NumberDecoration {
            body: currency.body,
            currency_symbol_id: Some(currency.currency_symbol_id),
            is_currency_suffix: currency.is_currency_suffix,
            units_id: UnitsId::Currency,
            ..decoration
        });
    }
    match named_currency {
        Some(currency) => wrap_inner_brackets(NumberDecoration {
            currency_symbol_id: Some(currency.currency_symbol_id),
            is_currency_suffix: currency.is_currency_suffix,
            units_id: UnitsId::Currency,
            ..decoration
        }),
        None => decoration,
    }
}

// Takes a currency written in letters off the value's start or end, past any sign, bracket or space. A run of letters
// longer than any name is given up at once, so a long text costs no more than a short one. Lengths are those JavaScript
// gives, in which a character outside the first 65,536 counts as two.
fn split_named_currency(value: &str) -> Option<NumberCurrency> {
    let characters: Vec<(usize, char)> = value.char_indices().collect();
    let count = characters.len();
    let offset = |index: usize| characters.get(index).map_or(value.len(), |&(byte_index, _)| byte_index);

    let mut name_start = 0;
    while name_start < count && is_currency_name_boundary(characters[name_start].1) {
        name_start += 1;
    }
    let mut name_end = name_start;
    let mut name_length = 0;
    while name_end < count && name_length <= MAX_CURRENCY_NAME_LENGTH && is_currency_name_character(characters[name_end].1) {
        name_length += characters[name_end].1.len_utf16();
        name_end += 1;
    }
    if name_end > name_start && name_length <= MAX_CURRENCY_NAME_LENGTH {
        if let Some(leading_name) = find_currency_name(&value[offset(name_start)..offset(name_end)]) {
            let body = format!("{}{}", &value[..offset(name_start)], trim_start(&value[offset(name_end)..]));
            return Some(NumberCurrency { body, currency_symbol_id: leading_name, is_currency_suffix: false });
        }
    }

    let mut name_finish = count;
    while name_finish > 0 && is_currency_name_boundary(characters[name_finish - 1].1) {
        name_finish -= 1;
    }
    let mut name_opening = name_finish;
    let mut name_length = 0;
    while name_opening > 0 && name_length <= MAX_CURRENCY_NAME_LENGTH && is_currency_name_character(characters[name_opening - 1].1) {
        name_length += characters[name_opening - 1].1.len_utf16();
        name_opening -= 1;
    }
    if name_opening == name_finish || name_length > MAX_CURRENCY_NAME_LENGTH {
        return None;
    }
    let trailing_name = find_currency_name(&value[offset(name_opening)..offset(name_finish)])?;
    let body = format!("{}{}", trim_end(&value[..offset(name_opening)]), &value[offset(name_finish)..]);
    Some(NumberCurrency { body, currency_symbol_id: trailing_name, is_currency_suffix: true })
}

// Characters that can stand before a currency name, or after one, and so are not part of it.
fn is_currency_name_boundary(character: char) -> bool {
    matches!(character, '(' | ')' | '+' | '-' | '%' | ' ' | MINUS_SIGN)
}

// Not a digit, a boundary or a space. Letters outside ASCII and the dots in names such as 'Fr.' are all name
// characters.
fn is_currency_name_character(character: char) -> bool {
    let is_digit_or_space = character <= ' ' || character.is_ascii_digit();
    !is_digit_or_space && !is_currency_name_boundary(character) && (character.is_ascii() || !is_whitespace(character))
}

// Turns '(5)' and '5-' into '-5'. A value that already has a sign is left as it is, and fails later, because '-5-' and
// '(+5)' say two things about the sign.
fn convert_accounting_negative(text: &str) -> (bool, bool, Cow<'_, str>) {
    let has_brackets = text.starts_with('(') && text.ends_with(')');
    let has_trailing_minus = !has_brackets && text.ends_with('-');
    if !has_brackets && !has_trailing_minus {
        return (false, false, Cow::Borrowed(text));
    }

    let inner_start = usize::from(has_brackets);
    let inner = if text.len() > inner_start { trim(&text[inner_start..text.len() - 1]) } else { "" };
    if inner.is_empty() || inner.starts_with(['+', '-']) { (false, false, Cow::Borrowed(text)) } else { (has_brackets, has_trailing_minus, Cow::Owned(format!("-{inner}"))) }
}

fn wrap_inner_brackets(decoration: NumberDecoration) -> NumberDecoration {
    let (has_brackets, _, signed_text) = convert_accounting_negative(&decoration.body);
    if has_brackets {
        let body = signed_text.into_owned();
        return NumberDecoration { body, has_brackets, ..decoration };
    }
    decoration
}

// A percent sign usually follows the number, but comes first in Turkish. Gives the body and whether the sign came
// first.
fn extract_percentage(signed_text: &str) -> Option<(String, bool)> {
    let (remainder, sign) = consume_sign_prefix(signed_text);
    let is_suffix = remainder.ends_with('%');
    if !is_suffix && !remainder.starts_with('%') {
        return None;
    }
    let body = trim(if is_suffix { &remainder[..remainder.len() - 1] } else { &remainder[1..] });
    if body.is_empty() { None } else { Some((format!("{sign}{body}"), !is_suffix)) }
}

// A symbol can come before or after the number, and the sign before the symbol stays in the body.
fn extract_currency(signed_text: &str) -> Option<NumberCurrency> {
    let (remainder, sign) = consume_sign_prefix(signed_text);

    let prefix_symbol = CURRENCY_SYMBOLS.iter().copied().find(|symbol| remainder.starts_with(symbol));
    if let Some(symbol) = prefix_symbol {
        let prefix_body = trim(&remainder[symbol.len()..]);
        if !prefix_body.is_empty() {
            return Some(NumberCurrency { body: format!("{sign}{prefix_body}"), currency_symbol_id: symbol, is_currency_suffix: false });
        }
    }

    let symbol = CURRENCY_SYMBOLS.iter().copied().find(|symbol| remainder.ends_with(symbol))?;
    let suffix_body = trim(&remainder[..remainder.len() - symbol.len()]);
    if suffix_body.is_empty() { None } else { Some(NumberCurrency { body: format!("{sign}{suffix_body}"), currency_symbol_id: symbol, is_currency_suffix: true }) }
}

fn consume_sign_prefix(value: &str) -> (&str, &str) {
    if value.starts_with(['+', '-']) { (trim_start(&value[1..]), &value[..1]) } else { (value, "") }
}

// ── Step 3: Digits ─ Every later step reads ASCII digits, a plain minus and no spaces. Spaces are only allowed as
// thousands groups, because taking out any others joins separate numbers, such as those of a phone number, into one.
// Gives the text without spaces, whether it was grouped by them, and the text as written.
fn compact_number_text(body: &str) -> (String, bool, String) {
    let (remainder, sign) = consume_sign_prefix(body);
    if !remainder.chars().any(is_whitespace) {
        return (format!("{sign}{remainder}"), false, remainder.to_string());
    }
    let is_space_grouped = is_space_grouped_number(remainder);
    let compact_text = if is_space_grouped { format!("{sign}{}", remainder.chars().filter(|&character| !is_whitespace(character)).collect::<String>()) } else { String::new() };
    (compact_text, is_space_grouped, remainder.to_string())
}

// One to three digits, then groups of a space and three digits, then an optional decimal mark and digits. The space is
// a plain, no-break, figure, thin or narrow no-break one.
fn is_space_grouped_number(text: &str) -> bool {
    let characters: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < characters.len() && index < 3 && characters[index].is_ascii_digit() {
        index += 1;
    }
    if index == 0 {
        return false;
    }
    let mut group_count = 0;
    while index + 3 < characters.len()
        && matches!(characters[index], ' ' | '\u{A0}' | '\u{2007}' | '\u{2009}' | '\u{202F}')
        && characters[index + 1..index + 4].iter().all(char::is_ascii_digit)
    {
        index += 4;
        group_count += 1;
    }
    if group_count == 0 {
        return false;
    }
    if index == characters.len() {
        return true;
    }
    matches!(characters[index], '.' | ',' | '٫') && index + 1 < characters.len() && characters[index + 1..].iter().all(char::is_ascii_digit)
}

// Characters that mean the same as an ASCII one, and direction marks, which are invisible and say nothing about a
// number. A direction mark is replaced by nothing.
fn replace_character(character: char) -> Option<&'static str> {
    match character {
        '\u{2212}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{FE63}' | '\u{FF0D}' => Some("-"),
        '\u{FF0B}' => Some("+"),
        '\u{FF0C}' => Some(","),
        '\u{FF0E}' => Some("."),
        '\u{FF05}' | '\u{066A}' => Some("%"),
        '\u{FF04}' => Some("$"),
        '\u{FFE5}' => Some("¥"),
        '\u{FFE1}' => Some("£"),
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => Some(""),
        _ => None,
    }
}

fn normalize_number_characters(value: &str) -> Cow<'_, str> {
    if value.is_ascii() {
        return Cow::Borrowed(value);
    }

    let mut normalized = String::with_capacity(value.len());
    for character in value.chars() {
        match replace_character(character) {
            Some(replacement) => normalized.push_str(replacement),
            None => normalized.push(translate_digit_character(character)),
        }
    }
    Cow::Owned(normalized)
}

fn translate_digit_character(character: char) -> char {
    match find_digit_script_start(character) {
        Some(start) => char::from(b'0' + (character as u32 - start) as u8),
        None => character,
    }
}

// A sign can only open the text or follow an 'e'.
fn has_only_number_characters(compact_text: &str) -> bool {
    if compact_text.is_empty() {
        return false;
    }
    let mut previous_character = None;
    for character in compact_text.chars() {
        let is_sign = character == '+' || character == '-';
        if is_sign && previous_character.is_some_and(|previous| previous != 'e' && previous != 'E') {
            return false;
        }
        if !is_sign && !is_number_character(character) {
            return false;
        }
        previous_character = Some(character);
    }
    true
}

fn is_number_character(character: char) -> bool {
    character.is_ascii_digit() || character == 'e' || character == 'E' || DECIMAL_SEPARATORS.contains(&character) || GROUPING_CHARACTERS.contains(&character)
}

// ── Step 4: Exponent ─ Gives the mantissa and the exponent, which is empty when there is none.
fn split_exponent(unsigned_text: &str) -> Option<(&str, String)> {
    let Some(exponent_index) = unsigned_text.find(['e', 'E']) else {
        return Some((unsigned_text, String::new()));
    };
    let exponent_digits = &unsigned_text[exponent_index + 1..];
    if is_signed_digits(exponent_digits) { Some((&unsigned_text[..exponent_index], format!("e{exponent_digits}"))) } else { None }
}

// An optional sign, then one or more digits.
fn is_signed_digits(text: &str) -> bool {
    is_ascii_digits(text.strip_prefix(['+', '-']).unwrap_or(text))
}

// ── Step 5: Separators ─ A separator used once may be the decimal mark, the last one first. Failing that, every
// separator is grouping.
fn read_separators(written_mantissa: &str, decimal_separator_id: Option<DecimalSeparatorId>) -> Option<NumberSeparators> {
    let is_trailing_point = written_mantissa.len() > 1 && written_mantissa.ends_with('.') && is_ascii_digits(&written_mantissa[..written_mantissa.len() - 1]);
    let mantissa = if is_trailing_point { &written_mantissa[..written_mantissa.len() - 1] } else { written_mantissa }; // '5.' is how some exports write a whole number.
    if is_ascii_digits(mantissa) {
        return Some(NumberSeparators {
            decimal_separator: None,
            fraction_digit_count: 0,
            grouping_character: None,
            has_fraction: false,
            is_separator_ambiguous: false,
            magnitude: mantissa.to_string(),
        });
    }

    let characters: Vec<char> = mantissa.chars().collect();
    for (separator, separator_index) in find_decimal_candidates(&characters) {
        let is_separator_ambiguous = is_ambiguous_separator(&characters, separator, separator_index);
        if is_separator_ambiguous && decimal_separator_id.is_some_and(|separator_id| separator_id.as_char() != separator) {
            continue;
        }
        if let Some((whole, fraction)) = read_decimal_parts(&characters, separator_index) {
            return Some(NumberSeparators {
                decimal_separator: Some(separator),
                fraction_digit_count: fraction.len(),
                grouping_character: find_grouping_character(&characters, Some(separator)),
                has_fraction: true,
                is_separator_ambiguous,
                magnitude: format!("{whole}.{fraction}"),
            });
        }
    }

    let whole_digits = if is_grouping_valid(&characters) { remove_grouping_characters(&characters) } else { None }?;
    if whole_digits.is_empty() {
        return None;
    }
    Some(NumberSeparators {
        decimal_separator: None,
        fraction_digit_count: 0,
        grouping_character: find_grouping_character(&characters, None),
        has_fraction: false,
        is_separator_ambiguous: false,
        magnitude: whole_digits,
    })
}

// The separators used exactly once, each with its place, the last in the text first.
fn find_decimal_candidates(mantissa: &[char]) -> Vec<(char, usize)> {
    let mut candidates: Vec<(char, usize)> = DECIMAL_SEPARATORS
        .iter()
        .filter_map(|&separator| {
            let mut places = mantissa.iter().enumerate().filter(|&(_, &character)| character == separator).map(|(index, _)| index);
            let first_place = places.next()?;
            if places.next().is_some() { None } else { Some((separator, first_place)) }
        })
        .collect();
    candidates.sort_by(|left, right| right.1.cmp(&left.1));
    candidates
}

// A lone '.' or ',' with three digits after it could be a decimal or a thousands separator. A leading zero rules out
// thousands, because a number written with groups does not start with one.
fn is_ambiguous_separator(mantissa: &[char], separator: char, separator_index: usize) -> bool {
    (separator == '.' || separator == ',') && mantissa.first() != Some(&'0') && mantissa.len() - separator_index - 1 == 3 && is_grouping_valid(mantissa)
}

// The fraction holds only digits, because grouping never runs past the decimal mark.
fn read_decimal_parts(mantissa: &[char], separator_index: usize) -> Option<(String, String)> {
    let whole_text = &mantissa[..separator_index];
    let fraction = &mantissa[separator_index + 1..];
    if fraction.is_empty() || !fraction.iter().all(char::is_ascii_digit) || !is_grouping_valid(whole_text) {
        return None;
    }
    let whole = remove_grouping_characters(whole_text)?;
    Some((if whole.is_empty() { "0".to_string() } else { whole }, fraction.iter().collect()))
}

// One grouping character throughout, with three-digit groups, or the Indian two-digit groups before a last group of
// three. Read in one pass, because every number with a separator is checked, some of them several times.
fn is_grouping_valid(text: &[char]) -> bool {
    let mut grouping_character = None;
    let mut group_length = 0;
    let mut all_group_lengths = Vec::new();
    for &character in text {
        if character.is_ascii_digit() {
            group_length += 1;
            continue;
        }
        let separator = if character == '’' { '\'' } else { character }; // Both apostrophes are the same character.
        if !GROUPING_CHARACTERS.contains(&separator) || grouping_character.is_some_and(|grouping| grouping != separator) {
            return false;
        }
        grouping_character = Some(separator);
        all_group_lengths.push(group_length);
        group_length = 0;
    }
    if grouping_character.is_none() {
        return true; // Empty, or only digits.
    }
    all_group_lengths.push(group_length);

    let first_group_length = all_group_lengths[0];
    let group_lengths = &all_group_lengths[1..];
    let has_valid_group_lengths = first_group_length > 0 && first_group_length <= 3 && !group_lengths.contains(&0);
    has_valid_group_lengths && (group_lengths.iter().all(|&length| length == 3) || is_indian_group_lengths(group_lengths))
}

// Two-digit groups before a last group of three, as in '12,34,567'.
fn is_indian_group_lengths(group_lengths: &[usize]) -> bool {
    group_lengths.len() >= 2 && group_lengths.last() == Some(&3) && group_lengths[..group_lengths.len() - 1].iter().all(|&length| length == 2)
}

fn remove_grouping_characters(text: &[char]) -> Option<String> {
    let mut digits = String::with_capacity(text.len());
    for &character in text {
        if character.is_ascii_digit() {
            digits.push(character);
        } else if !GROUPING_CHARACTERS.contains(&character) {
            return None;
        }
    }
    Some(digits)
}

fn find_grouping_character(mantissa: &[char], decimal_separator: Option<char>) -> Option<char> {
    mantissa.iter().copied().find(|&character| Some(character) != decimal_separator && !character.is_ascii_digit())
}

// ── Step 6: Value ─ A whole number too large to be exact as a float is a 64-bit integer. One too large for 64 bits is
// not a number at all: such long runs of digits are codes, such as card or account numbers, which no store can hold as
// a number and no one adds up, so they are read as text.
fn convert_normalized_number(normalized_number: &str, has_fraction: bool) -> Option<NumericValue> {
    if !has_fraction && normalized_number.len() > MAX_BIGINT_SAFE_LENGTH && is_signed_digits(normalized_number) {
        let integer_value = normalized_number.parse::<i64>().ok()?; // Beyond 64 bits.
        if (integer_value as f64).abs() > MAX_SAFE_INTEGER || integer_value.unsigned_abs() > MAX_SAFE_INTEGER as u64 {
            return Some(NumericValue::BigInt(integer_value));
        }
    }
    normalized_number.parse::<f64>().ok().filter(|value| value.is_finite()).map(NumericValue::Number)
}

// Moves the decimal point two places to the left in the text, so '12.5' becomes '0.125' exactly. Dividing by 100 would
// not, because 1.1 / 100 is 0.011000000000000001.
fn shift_decimal_point(normalized_number: &str) -> String {
    if let Some((exponent_index, exponent)) = find_exponent(normalized_number) {
        // JavaScript writes the new exponent as a number. One this large is written with an exponent of its own, and
        // the text is then not a number.
        let shifted_exponent = exponent - 2.0;
        if shifted_exponent.abs() >= MAX_EXPONENT_TEXT {
            return "NaN".to_string();
        }
        return format!("{}e{shifted_exponent:.0}", &normalized_number[..exponent_index]);
    }

    let sign_length = count_sign_characters(normalized_number);
    let (whole, fraction) = normalized_number[sign_length..].split_once('.').unwrap_or((&normalized_number[sign_length..], ""));
    let padded_whole = format!("{whole:0>3}");
    let split_index = padded_whole.len() - 2;
    format!("{}{}.{}{fraction}", &normalized_number[..sign_length], &padded_whole[..split_index], &padded_whole[split_index..])
}

// The place of a trailing exponent's 'e', and the exponent as a number.
fn find_exponent(normalized_number: &str) -> Option<(usize, f64)> {
    let exponent_index = normalized_number.rfind(['e', 'E'])?;
    let exponent_digits = &normalized_number[exponent_index + 1..];
    if is_signed_digits(exponent_digits) { Some((exponent_index, exponent_digits.parse::<f64>().unwrap_or(f64::NAN))) } else { None }
}

// ── Describing ─ What the callers report about a reading.
fn determine_number_type_key(reading: &NumberReading) -> TypeKey {
    match reading.numeric_value {
        NumericValue::BigInt(_) => TypeKey::NumericBigint,
        NumericValue::Number(value) if !reading.has_fraction && is_safe_integer(value) => TypeKey::NumericInteger,
        NumericValue::Number(_) => TypeKey::NumericDecimal,
    }
}

fn determine_proven_decimal_separator(reading: &NumberReading) -> Option<DecimalSeparatorId> {
    if reading.is_separator_ambiguous {
        return None;
    }
    match (reading.decimal_separator, reading.grouping_character) {
        (Some('.'), _) => Some(DecimalSeparatorId::Point),
        (Some(','), _) => Some(DecimalSeparatorId::Comma),
        (_, Some(',')) => Some(DecimalSeparatorId::Point),
        (_, Some('.')) => Some(DecimalSeparatorId::Comma),
        _ => None,
    }
}

fn construct_numeric_measure(reading: &NumberReading) -> NumericMeasure {
    NumericMeasure { decimal_places: count_decimal_places(reading), numeric_value: reading.numeric_value, whole_digit_count: count_whole_digits(reading) }
}

// As written, before any shift for a percentage. Scientific notation moves the decimal point by its exponent, so '1e-5'
// has five decimal places.
fn count_decimal_places(reading: &NumberReading) -> f64 {
    let written_decimal_places = if reading.has_fraction { reading.fraction_digit_count as f64 } else { 0.0 };
    if !reading.is_scientific {
        return written_decimal_places;
    }
    let exponent = find_exponent(&reading.normalized_number).map_or(0.0, |(_, exponent)| exponent);
    (written_decimal_places - exponent).max(0.0)
}

// Zero before the decimal point still counts as one digit, as it is written. Scientific notation hides the digits, so
// they come from the size of the number.
fn count_whole_digits(reading: &NumberReading) -> f64 {
    if reading.is_scientific {
        let size = reading.numeric_value.as_f64().abs();
        return (floor_log10(size) + 1.0).max(1.0);
    }

    let normalized_number = reading.normalized_number.as_bytes();
    let whole_end = normalized_number.iter().position(|&byte| byte == b'.').unwrap_or(normalized_number.len());
    let mut whole_start = count_sign_characters(&reading.normalized_number);
    while whole_start < whole_end && normalized_number[whole_start] == b'0' {
        whole_start += 1;
    }
    (whole_end - whole_start).max(1) as f64
}

fn count_sign_characters(text: &str) -> usize {
    usize::from(text.starts_with(['-', '+']))
}

// An optional sign, a zero, then another digit.
fn has_leading_zero(normalized_number: &str) -> bool {
    let bytes = &normalized_number.as_bytes()[count_sign_characters(normalized_number)..];
    bytes.len() > 1 && bytes[0] == b'0' && bytes[1].is_ascii_digit()
}

// Describes how a number is written: its digits, each a '9', with its separators, decoration and accounting negative,
// but not its sign. So '99' and '99,9' differ, and '1,234.50' and '9,876.54' share '9,999.99'.
fn build_number_format_id(reading: &NumberReading) -> FormatId {
    // A plain number is written in digits and a '.', each one byte, so its length needs no counting.
    let written_length = reading.written_number.len();
    if reading.is_plain && written_length <= MAX_KEPT_FORMAT_LENGTH {
        return FormatId::PlainNumber { written_length: written_length as u8, fraction_digit_count: reading.fraction_digit_count as u8 };
    }
    FormatId::Text(build_decorated_number_format_id(reading))
}

fn build_decorated_number_format_id(reading: &NumberReading) -> String {
    let number_text = build_number_mask(&reading.written_number);
    let format_id = match (reading.units_id, reading.currency_symbol_id) {
        (UnitsId::Percentage, _) if reading.is_percentage_prefix => format!("%{number_text}"),
        (UnitsId::Percentage, _) => format!("{number_text}%"),
        (_, Some(currency_symbol_id)) if reading.is_currency_suffix => format!("{number_text}{currency_symbol_id}"),
        (_, Some(currency_symbol_id)) => format!("{currency_symbol_id}{number_text}"),
        _ => number_text,
    };
    if reading.has_brackets {
        return format!("({format_id})");
    }
    if reading.has_trailing_minus { format!("{format_id}-") } else { format_id }
}

// A plain number has no decoration, so its format is its digits and its '.'.
pub(super) fn build_plain_number_format_id(written_length: usize, fraction_digit_count: usize) -> String {
    if fraction_digit_count == 0 {
        return "9".repeat(written_length);
    }
    let mut format_id = String::with_capacity(written_length);
    format_id.extend(std::iter::repeat_n('9', written_length - fraction_digit_count - 1));
    format_id.push('.');
    format_id.extend(std::iter::repeat_n('9', fraction_digit_count));
    format_id
}

// Each digit becomes a '9' and every kind of space a plain one. Digits in other scripts were made ASCII before this.
fn build_number_mask(written_number: &str) -> String {
    written_number
        .chars()
        .map(|character| {
            if character.is_ascii_digit() {
                '9'
            } else if is_whitespace(character) {
                ' '
            } else {
                character
            }
        })
        .collect()
}
